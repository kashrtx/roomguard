//! The settings window.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, Color32, Rect, RichText, Sense};

use crate::audio::{AudioCmd, AudioHandle};
use crate::config::{AppConfig, Lens, PtzKind};
use crate::engine::types::{Model, SirenModel};
use crate::engine::{EngineHandle, EngineMsg, View};
use crate::notify::NtfyCfg;
use crate::theme;
use crate::update::{UpdateState, Updater};
use crate::util;
use crate::vision::{CamCmd, CameraHandle};

fn audio_device_picker(ui: &mut egui::Ui, label: &str, value: &mut Option<String>, default: &str, devices: &[crate::audio::Endpoint]) -> bool {
    let display = match value.as_deref() {
        None => default,
        Some(selected) => devices.iter().find(|device| device.matches(Some(selected)))
            .map(|device| device.label.as_str())
            .unwrap_or_else(|| if selected.parse::<cpal::DeviceId>().is_ok() { "Selected device unavailable" } else { selected }),
    };
    let mut changed = false;
    egui::ComboBox::from_id_salt(("sound-output", label)).selected_text(display).width(230.0).show_ui(ui, |ui| {
        changed |= ui.selectable_value(value, None, default).changed();
        for device in devices {
            changed |= ui.selectable_value(value, Some(device.id.clone()), &device.label).changed();
        }
    });
    changed
}

const TABS: [&str; 9] = ["General", "Panel", "Camera", "Sound", "Phone alerts", "Updates", "Home Assistant", "About", "Network"];
const ABOUT_TAB: u8 = 7;
const NETWORK_TAB: u8 = 8;
const INSTALLER_TAB: u8 = 9;

#[derive(Default)]
struct InstallerAccess {
    taps: u8,
    requested: Option<Model>,
    unlocked: Option<Model>,
    code: String,
    error: Option<&'static str>,
    reply: Option<Receiver<Result<(), &'static str>>>,
    focus: bool,
}

#[derive(Default)]
pub struct SettingsView {
    pub open: bool,
    pub restart: bool,
    pub rerun_setup: bool,
    pub tab: u8,
    home_ui: super::home::HomeUi,
    new_pass: String,
    lan_mode: Option<crate::lan::Mode>,
    lan_address: String,
    lan_code: String,
    enroll_name: String,
    face_tex: Option<egui::TextureHandle>,
    face_seq: u64,
    confirm_wipe: bool,
    /// Set once you confirm erasing everything; the app does the erasing.
    pub wipe: bool,
    panel_ui: super::installer::InstallerState,
    installer: InstallerAccess,
}

/// Draws a QR code for `data`.
pub fn qr(ui: &mut egui::Ui, data: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return;
    };
    let n = code.width();
    let colors = code.to_colors();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 6.0, Color32::WHITE);
    let quiet = 2.0;
    let cell = size / (n as f32 + quiet * 2.0);
    for y in 0..n {
        for x in 0..n {
            if colors[y * n + x] == qrcode::Color::Dark {
                let min = rect.min + egui::vec2((x as f32 + quiet) * cell, (y as f32 + quiet) * cell);
                p.rect_filled(Rect::from_min_size(min, egui::vec2(cell + 0.35, cell + 0.35)), 0.0, Color32::BLACK);
            }
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(theme::heading(title));
    ui.add_space(4.0);
}

impl SettingsView {
    fn lock_installer(&mut self) {
        self.installer = InstallerAccess::default();
        self.panel_ui = super::installer::InstallerState::default();
        if self.tab == INSTALLER_TAB {
            self.tab = ABOUT_TAB;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn window(&mut self, ctx: &egui::Context, cfg: &mut AppConfig, changed: &mut bool, view: &View, engine: &EngineHandle, cam: &CameraHandle, audio: &AudioHandle, updater: &Updater) {
        if !self.open {
            self.home_ui.close_popups();
            self.lock_installer();
            return;
        }
        if view.protection_active()
            || self.installer.unlocked.or(self.installer.requested).is_some_and(|model| model != view.model)
        {
            self.lock_installer();
        }
        if let Some(reply) = self.installer.reply.take() {
            match reply.try_recv() {
                Ok(Ok(())) => {
                    self.installer.unlocked = self.installer.requested.take();
                    self.tab = INSTALLER_TAB;
                }
                Ok(Err(error)) => {
                    self.installer.error = Some(error);
                    self.installer.focus = true;
                }
                Err(TryRecvError::Empty) => self.installer.reply = Some(reply),
                Err(TryRecvError::Disconnected) => self.installer.error = Some("RoomGuard could not check the code. Try again."),
            }
        }
        let installer_open = self.installer.unlocked == Some(view.model);
        let mut open = self.open;
        let network_keypad = engine.lan.mode == crate::lan::Mode::Keypad;
        if network_keypad && !matches!(self.tab, 2 | 3 | 5 | 7 | 8) {
            self.tab = NETWORK_TAB;
        }
        if self.tab >= INSTALLER_TAB && !installer_open {
            self.tab = ABOUT_TAB;
        }
        let window_bounds = ctx.screen_rect().shrink(12.0);
        egui::Window::new("Settings")
            .constrain_to(window_bounds)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([826.0, 521.0])
            .min_size([700.0, 400.0])
            .max_size(window_bounds.size() - egui::vec2(26.0, 78.0))
            .show(ctx, |ui| {
                let avail_w = ui.available_width();
                let nav_w = 146.0;
                let body_w = (avail_w - nav_w - 26.0).max(400.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(nav_w);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                        for i in [0, 1, 2, 3, 4, 6, 8, 5, 7, 9] {
                            if i == INSTALLER_TAB as usize && !installer_open {
                                continue;
                            }
                            let name = TABS.get(i).copied().unwrap_or("Installer");
                            if network_keypad && !matches!(i, 2 | 3 | 5 | 7 | 8) {
                                continue;
                            }
                            if i == 5 || i == INSTALLER_TAB as usize {
                                ui.add_space(7.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                            let selected = self.tab == i as u8;
                            let btn = egui::Button::new(
                                RichText::new(name)
                                    .font(if selected { theme::semi(13.5) } else { theme::regular(13.5) })
                                    .color(if selected { theme::TEXT } else { theme::MUTED }),
                            )
                            .selected(selected)
                            .rounding(8.0)
                            .min_size(egui::vec2(nav_w, 32.0));
                            if ui.add(btn).clicked() {
                                if self.tab != i as u8 {
                                    self.home_ui.close_popups();
                                }
                                self.tab = i as u8;
                                if self.tab != ABOUT_TAB && !installer_open {
                                    self.lock_installer();
                                }
                            }
                        }
                    });
                    ui.separator();
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.set_width(body_w);
                        ui.set_max_width(body_w);
                        let tab_label = TABS.get(usize::from(self.tab)).copied().unwrap_or("Installer");
                        ui.heading(tab_label);
                        ui.add_space(4.0);
                        ui.separator();
                        let body_height = ui.available_height().min(window_bounds.height() - 122.0);
                        egui::ScrollArea::vertical()
                            .id_salt(("settings-body", self.tab))
                            .max_height(body_height)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                                let inner_w = (body_w - 14.0).max(380.0);
                                ui.set_width(inner_w);
                                ui.set_max_width(inner_w);
                                match self.tab {
                                    0 => self.general(ui, cfg, changed, view),
                                    1 => super::installer::ui(ui, cfg, changed, view, engine),
                                    2 => self.camera(ui, cfg, changed, cam, view.protection_active() || network_keypad),
                                    3 => self.sound(ui, cfg, changed, view, engine, audio),
                                    4 => self.monitoring(ui, cfg, changed, view, engine),
                                    5 => self.updates(ui, cfg, changed, updater, network_keypad || !view.protection_active()),
                                    6 => self.home_ui.ui(ui, cfg, changed, view, engine),
                                    NETWORK_TAB => self.network(ui, cfg, changed, view, engine),
                                    INSTALLER_TAB if installer_open => {
                                        if ui.button("Lock Installer").clicked() {
                                            self.lock_installer();
                                        } else {
                                            super::installer::advanced_ui(ui, &view.prog, view.protection_active(), engine, &mut self.panel_ui);
                                        }
                                    }
                                    _ => self.about(ui, view, engine),
                                }
                            });
                    });
                });
            });
        self.open = open;
        if !open {
            self.home_ui.close_popups();
            self.lock_installer();
        }
    }

    fn network(&mut self, ui: &mut egui::Ui, cfg: &mut AppConfig, changed: &mut bool, view: &View, engine: &EngineHandle) {
        use crate::lan::Mode;
        let current = engine.lan.mode;
        let can_change = !view.protection_active() || current == Mode::Keypad;
        section(ui, "Network role");
        let next = self.lan_mode.get_or_insert(current);
        ui.add_enabled_ui(can_change, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (mode, label) in [(Mode::Local, "Standalone"), (Mode::Host, "Host"), (Mode::Keypad, "Keypad")] {
                    ui.selectable_value(next, mode, label);
                }
            });
            if *next == Mode::Host || *next == Mode::Keypad {
                *changed |= ui.add(egui::TextEdit::singleline(&mut cfg.lan.name).hint_text("Device name").char_limit(40).desired_width(230.0)).changed();
            }
            if *next != current && ui.button("Apply and restart").clicked() {
                cfg.lan.mode = *next;
                self.restart = true;
                *changed = true;
            }
        });
        if !can_change {
            ui.label(theme::muted("Disarm the host to change its network role or camera assignments."));
        }
        if current == Mode::Local {
            ui.label(theme::muted("Host shares this alarm on your network. Keypad joins an alarm hosted by another computer."));
            return;
        }
        let display = engine.lan.display();
        ui.label(theme::muted(&display.message));
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        if current == Mode::Host {
            section(ui, "Pair a keypad");
            if let Some(address) = crate::lan::host_address() {
                ui.label(format!("Local address  {address}"));
            }
            if ui.button("Generate pairing code").clicked() { engine.lan.invite(); }
            if let Some((code, seconds)) = display.invite {
                theme::card().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{} {}", &code[..3], &code[3..])).monospace().size(34.0).color(theme::GREEN));
                        if ui.button("Copy code").clicked() { ui.ctx().copy_text(code.clone()); }
                    });
                    ui.label(theme::muted(format!("Single use · Expires in {seconds}s")));
                    ui.label("Enter the code on the other keypad, then approve it here.");
                });
            }
            if !display.seeking.is_empty() {
                section(ui, "Looking for a host");
                for seeker in &display.seeking {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&seeker.name).strong());
                        ui.label(theme::muted(seeker.address.to_string()));
                    });
                }
                ui.label(theme::muted("Share the pairing code with the keypad you recognize, then approve its request here."));
            }
            for join in display.pending {
                ui.push_id(&join.id, |ui| {
                    ui.group(|ui| {
                        ui.label(RichText::new(&join.name).strong());
                        ui.label(theme::muted(format!("{} · {}", join.address, if join.camera { "Keypad and camera" } else { "Keypad" })));
                        ui.horizontal_wrapped(|ui| {
                            if super::accent_button(ui, "Approve", theme::GREEN).clicked() { engine.lan.approve(&join.id, true); }
                            if ui.button("Deny").clicked() { engine.lan.approve(&join.id, false); }
                        });
                    });
                });
            }
            if !display.devices.is_empty() { section(ui, "Approved devices"); }
            for device in &display.devices {
                ui.push_id(&device.id, |ui| {
                    ui.group(|ui| {
                        ui.label(RichText::new(&device.name).strong());
                        ui.label(theme::muted(if device.online { "Connected" } else { "Offline" }));
                        ui.horizontal_wrapped(|ui| {
                            if device.camera {
                                ui.add_enabled_ui(can_change, |ui| {
                                    let prior = if device.model == Some(view.model) { device.zone } else { 0 };
                                    let mut zone = prior;
                                    egui::ComboBox::from_id_salt("camera-zone").width(188.0)
                                        .selected_text(if zone == 0 { "Camera unassigned".into() } else { format!("Camera zone {zone:02}") })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut zone, 0, "Camera unassigned");
                                            for z in &view.zones {
                                                let in_use = z.camera || view.home_zones.get(z.num as usize - 1).copied().unwrap_or(false)
                                                    || display.devices.iter().any(|other| other.id != device.id && other.model == Some(view.model) && other.zone == z.num);
                                                if (!in_use && !z.kind.is_24h() && z.kind != crate::engine::types::ZoneKind::Null) || z.num == zone {
                                                    ui.selectable_value(&mut zone, z.num, format!("{:02} · {}", z.num, z.label));
                                                }
                                            }
                                        });
                                    if zone != prior { engine.lan.assign(&device.id, view.model, zone); }
                                    if let Some(z) = view.zones.iter().find(|z| z.num == prior) {
                                        if z.camera || view.home_zones.get(z.num as usize - 1).copied().unwrap_or(false)
                                            || z.kind.is_24h() || z.kind == crate::engine::types::ZoneKind::Null {
                                            ui.label(RichText::new("Choose another zone. This zone is in use or has a different purpose.").color(theme::AMBER));
                                        }
                                    }
                                });
                            }
                            if ui.button("Revoke access").clicked() { engine.lan.revoke(&device.id); }
                        });
                    });
                });
            }
        } else {
            section(ui, "Local keypad");
            *changed |= ui.checkbox(&mut cfg.lan.siren, "Play the host siren here").changed();
            *changed |= ui.checkbox(&mut cfg.lan.share_camera, "Share this webcam as a motion sensor").changed();
            ui.label(theme::muted("Approve the camera and assign its zone on the host. This keypad sends motion state."));
            section(ui, "Find your host");
            if ui.button("Discover hosts").clicked() { engine.lan.discover(); }
            if self.lan_address.is_empty() && display.hosts.len() == 1 {
                self.lan_address = display.hosts[0].address.clone();
            }
            for host in display.hosts {
                if ui.selectable_label(self.lan_address == host.address, format!("{} · {}", host.name, host.address)).clicked() {
                    self.lan_address = host.address;
                }
            }
            ui.add(egui::TextEdit::singleline(&mut self.lan_address).hint_text("Host IPv4 address").char_limit(15).desired_width(230.0));
            ui.add(egui::TextEdit::singleline(&mut self.lan_code).hint_text("Six-digit code").char_limit(7).desired_width(145.0));
            ui.horizontal_wrapped(|ui| {
                let ready = !self.lan_address.trim().is_empty() && self.lan_code.bytes().filter(u8::is_ascii_digit).count() == 6;
                if ui.add_enabled(ready, egui::Button::new("Request approval")).clicked() {
                    engine.lan.pair(self.lan_address.clone(), std::mem::take(&mut self.lan_code), cfg.lan.name.clone(), cfg.lan.share_camera);
                }
                if ui.button("Forget host").clicked() { engine.lan.forget(); }
            });
        }
    }

    fn general(&mut self, ui: &mut egui::Ui, cfg: &mut AppConfig, changed: &mut bool, view: &View) {
        section(ui, "You");
        ui.horizontal(|ui| {
            ui.label("Your name");
            if ui.add(egui::TextEdit::singleline(&mut cfg.admin_name).desired_width(220.0)).changed() {
                *changed = true;
            }
        });
        ui.add(egui::Label::new(theme::muted("The operator uses it when they message or call you.")).wrap());

        section(ui, "Keypad");
        ui.add_enabled_ui(!view.protection_active(), |ui| {
            if ui.radio_value(&mut cfg.model, Model::Pc1550, "LED keypad (RmG Classic, PC1550 compatible, 6 zones)").changed() {
                *changed = true;
            }
            if ui.radio_value(&mut cfg.model, Model::Pc1832, "LCD keypad (GuardSeries, PC1832, 32 zones)").changed() {
                *changed = true;
            }
            if ui.radio_value(&mut cfg.model, Model::Vista20p, "Voice LCD keypad (VistaGuard 20P, 6160V, 48 zones)").changed() {
                *changed = true;
            }
        });
        if view.protection_active() {
            ui.add(egui::Label::new(theme::muted("Disarm or clear the active alarm to switch panels.")).wrap());
        }
        ui.add(
            egui::Label::new(theme::muted(
                "Each panel keeps its own codes, programming and history, so you can switch back and forth.",
            ))
            .wrap(),
        );

        section(ui, "Zone names");
        let model = cfg.model;
        let cam_cfg = cfg.camera.clone();
        let ha_cfg = cfg.home_assistant.clone();
        let labels = cfg.labels_mut(model);
        let zones = super::zone_page(ui, egui::Id::new(("zone-name-page", model.file_key())), labels.len());
        egui::Grid::new("settings-zones").num_columns(3).spacing([10.0, 6.0]).show(ui, |ui| {
            for zone in zones {
                let z = zone as u8;
                let label = &mut labels[zone - 1];
                ui.add(egui::Label::new(RichText::new(format!("Zone {:02}", z)).color(theme::MUTED)).extend());
                let edit = ui.add_sized([195.0, 24.0], egui::TextEdit::singleline(label).char_limit(24));
                if edit.changed() {
                    *changed = true;
                }
                if model == Model::Vista20p {
                    let (spoken, matched) = crate::audio::voice::spoken_zone_preview(label, z);
                    edit.on_hover_text(if matched {
                        format!("6160V voice will speak: \"{}\"", spoken)
                    } else {
                        format!("Words not in 6160V voice ROM. LCD shows your name, voice falls back to: \"{}\"", spoken)
                    });
                }
                let kind_null = view.zones.get(zone - 1).is_some_and(|zv| zv.kind == crate::engine::types::ZoneKind::Null);
                let role = if ha_cfg.binding(model, z).is_some() {
                    if ha_cfg.panel_link() != crate::home_assistant::PanelLink::Independent && !ha_cfg.ha_zones_trigger_alarm {
                        "Home Assistant (mirror)"
                    } else {
                        "Home Assistant"
                    }
                } else if kind_null {
                    "Not used (enable in Panel or HA)"
                } else if cam_cfg.enabled {
                    if z == 1 {
                        if cam_cfg.doorway.is_some() { "Doorway (on map)" } else { "Whole camera view" }
                    } else if cam_cfg.zone_rect(z).is_some() {
                        "Drawn on map"
                    } else if z == 2 && cam_cfg.uses_room_fallback() {
                        "Rest of room"
                    } else if z <= 8 {
                        "Simulated (drawable on map)"
                    } else {
                        "Simulated"
                    }
                } else {
                    "Simulated (webcam off)"
                };
                if model == Model::Vista20p {
                    let (_, matched) = crate::audio::voice::spoken_zone_preview(label, z);
                    if !matched && !kind_null && !label.trim().is_empty() {
                        ui.label(RichText::new(format!("{role} · voice: Zone {z}")).size(12.0).color(theme::AMBER));
                    } else {
                        ui.label(theme::muted(role));
                    }
                } else {
                    ui.label(theme::muted(role));
                }
                ui.end_row();
            }
        });
        ui.add(
            egui::Label::new(theme::muted(
                "The LCD keypad displays the first 14 characters of each zone name. You can also edit names, types, and sensors together in Panel or Home Assistant.",
            ))
            .wrap(),
        );
        if model == Model::Vista20p {
            ui.add_space(4.0);
            egui::CollapsingHeader::new("6160V speakable zone words (48 words)")
                .id_salt("vista-vocab-general")
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(theme::muted(
                            "Just like a real 6160V voice keypad, only words stored in the onboard voice ROM can be spoken aloud (up to 3 words per zone; 'Doorway', 'First', 'Second', 'Third' also map to Door/1st/2nd/3rd). Any custom name still appears on the LCD, and voice announces 'Zone XX' if no words match:",
                        ))
                        .wrap(),
                    );
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(RichText::new(crate::audio::voice::vocab_display_list()).size(12.0).color(theme::TEXT))
                            .wrap(),
                    );
                });
        }

        section(ui, "Graphics");
        if ui.checkbox(&mut cfg.ui.opengl, "Use OpenGL instead of Direct3D, Vulkan or Metal").changed() {
            *changed = true;
        }
        ui.add(
            egui::Label::new(theme::muted(
                "RoomGuard draws on your graphics card. Only turn this on if the window looks wrong or won't draw. It takes effect the next time RoomGuard starts.",
            ))
            .wrap(),
        );

        section(ui, "Camera view");
        if ui.checkbox(&mut cfg.ui.show_motion, "Show motion").changed() {
            *changed = true;
        }
        if ui.checkbox(&mut cfg.ui.show_tracks, "Show tracked people and where they're heading").changed() {
            *changed = true;
        }

        section(ui, "Staying on guard");
        if ui.checkbox(&mut cfg.close_needs_code, "Ask for my code before RoomGuard can be closed while armed").changed() {
            *changed = true;
        }
        if ui.checkbox(&mut cfg.keep_awake, "Keep the computer from sleeping while armed").changed() {
            *changed = true;
        }
        if ui.checkbox(&mut cfg.autostart, "Open RoomGuard when I sign in to this computer").changed() {
            *changed = true;
        }
        ui.add(
            egui::Label::new(theme::muted(
                "If RoomGuard is shut down some other way while armed, it comes back armed the next time it starts and lets you know on your phone.",
            ))
            .wrap(),
        );

        section(ui, "Saved data");
        let dir = util::data_dir();
        ui.add(
            egui::Label::new(theme::muted(format!(
                "Codes, faces, the room map and history are saved in {}. Deleting or updating the app never touches this folder.",
                dir.display()
            )))
            .wrap(),
        );
        ui.horizontal(|ui| {
            if ui.button("Open the data folder").clicked() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = open::that(&dir);
            }
            if ui.button("Run setup wizard again").clicked() {
                self.rerun_setup = true;
                self.open = false;
            }
        });
        ui.add(
            egui::Label::new(theme::muted(
                "Running the setup again keeps your codes, faces and history and lets you pick everything else over.",
            ))
            .wrap(),
        );

        section(ui, "Start over");
        ui.add(
            egui::Label::new(theme::muted(
                "Erases everything RoomGuard saved on this computer: codes, panel programming, faces, room maps, history and settings. Then it restarts with the setup wizard, like the day you installed it.",
            ))
            .wrap(),
        );
        if view.protection_active() {
            ui.label(theme::muted("Disarm or clear the active alarm to start over."));
        } else if !self.confirm_wipe {
            if ui.button("Erase everything and start over").clicked() {
                self.confirm_wipe = true;
            }
        } else {
            ui.label(RichText::new("This can't be undone. Your codes, faces, room maps and history will be gone.").color(theme::AMBER));
            ui.horizontal(|ui| {
                if super::accent_button(ui, "Erase and start over", theme::RED).clicked() {
                    self.confirm_wipe = false;
                    self.wipe = true;
                    self.open = false;
                }
                if ui.button("Cancel").clicked() {
                    self.confirm_wipe = false;
                }
            });
        }
    }

    fn camera(&mut self, ui: &mut egui::Ui, cfg: &mut AppConfig, changed: &mut bool, cam: &CameraHandle, armed: bool) {
        let c = &mut cfg.camera;
        let (devices, people, enroll, preview) = cam
            .shared
            .lock()
            .map(|s| (s.devices.clone(), s.people.clone(), s.enroll.clone(), s.preview.clone()))
            .unwrap_or_default();
        section(ui, "Camera source");
        if ui.checkbox(&mut c.enabled, "Use webcam").changed() {
            *changed = true;
        }
        if !c.enabled {
            ui.label(theme::muted("Webcam capture is off. Home Assistant zones and text alerts still work."));
        }
        ui.horizontal(|ui| {
            let current = devices
                .iter()
                .find(|d| d.0 == c.device)
                .map(|d| d.1.clone())
                .unwrap_or_else(|| format!("Camera {}", c.device));
            egui::ComboBox::new("camera-device", "").selected_text(current).width(260.0).show_ui(ui, |ui| {
                for (idx, name) in &devices {
                    if ui.selectable_value(&mut c.device, *idx, name).changed() {
                        c.device_name = name.clone();
                        *changed = true;
                    }
                }
            });
            if ui.button("Look again").clicked() {
                cam.send(CamCmd::Rescan);
            }
        });
        if ui.checkbox(&mut c.mirror, "Mirror the picture").changed() {
            *changed = true;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Lens");
            for lens in [Lens::Normal, Lens::Wide, Lens::Fisheye] {
                if ui.radio_value(&mut c.lens, lens, lens.label()).changed() {
                    *changed = true;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Motion sensitivity");
            if ui.add(egui::Slider::new(&mut c.sensitivity, 1..=5)).changed() {
                *changed = true;
            }
        });

        section(ui, "Pan and tilt");
        ui.horizontal_wrapped(|ui| {
            for kind in [PtzKind::Fixed, PtzKind::Uvc, PtzKind::Obsbot] {
                if ui.radio_value(&mut c.ptz.kind, kind, kind.label()).changed() {
                    *changed = true;
                }
            }
        });
        if c.ptz.kind != PtzKind::Fixed {
            if ui.checkbox(&mut c.ptz.follow, "Follow people, and search where they went when they get away").changed() {
                *changed = true;
            }
            ui.horizontal(|ui| {
                if ui.checkbox(&mut c.ptz.invert_pan, "Reverse pan").changed() {
                    *changed = true;
                }
                if ui.checkbox(&mut c.ptz.invert_tilt, "Reverse tilt").changed() {
                    *changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Give up searching after");
                if ui.add(egui::Slider::new(&mut c.ptz.search_secs, 5.0..=60.0).suffix(" s")).changed() {
                    *changed = true;
                }
            });
            if c.ptz.kind == PtzKind::Obsbot {
                ui.horizontal_wrapped(|ui| {
                    ui.label("OBSBOT Center address");
                    if ui.add(egui::TextEdit::singleline(&mut c.ptz.obsbot_host).desired_width(130.0)).changed() {
                        *changed = true;
                    }
                    ui.label("port");
                    if ui.add(egui::DragValue::new(&mut c.ptz.obsbot_port).range(1..=65535)).changed() {
                        *changed = true;
                    }
                });
                if ui.checkbox(&mut c.ptz.obsbot_four_args, "Send the four value gimbal command (newer OBSBOT Center versions)").changed() {
                    *changed = true;
                }
                ui.label(theme::muted("In OBSBOT Center, turn on OSC remote control with receive port 16284 and turn off its own AI tracking."));
            }
            if c.ptz.kind == PtzKind::Uvc && cfg!(target_os = "macos") {
                ui.label(RichText::new("macOS doesn't let apps steer USB pan and tilt cameras. Use an OBSBOT through OBSBOT Center instead.").color(theme::AMBER));
            }
            ui.label(theme::muted("After choosing, open the camera's Room map and press Map the room once so it can measure how it turns."));
        }

        section(ui, "Faces");
        if ui.add_enabled(!armed, egui::Checkbox::new(&mut c.faces, "Recognize faces")).changed() {
            *changed = true;
        }
        ui.add_enabled_ui(c.faces && !armed, |ui| {
            if ui.checkbox(&mut c.face_disarm, "Allow face disarm with a head-turn check").changed() {
                *changed = true;
            }
            ui.label(theme::muted("During entry delay, follow the head-turn prompt or enter your code."));
            ui.horizontal_wrapped(|ui| {
                ui.label("Matching");
                for (v, name) in [(1u8, "Relaxed"), (2, "Balanced"), (3, "Strict")] {
                    if ui.radio_value(&mut c.strictness, v, name).changed() {
                        *changed = true;
                    }
                }
            });
            for (name, samples) in &people {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).font(theme::semi(13.5)));
                    ui.label(theme::muted(format!("{} samples", samples)));
                    if ui.small_button("Forget").clicked() {
                        cam.send(CamCmd::Forget(name.clone()));
                    }
                });
            }
            if let Some(pv) = &preview {
                if pv.seq != self.face_seq && pv.frame.data.len() == pv.frame.w * pv.frame.h * 3 {
                    self.face_seq = pv.seq;
                    let img = egui::ColorImage::from_rgb([pv.frame.w, pv.frame.h], &pv.frame.data);
                    match &mut self.face_tex {
                        Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                        None => self.face_tex = Some(ui.ctx().load_texture("settings-face-preview", img, egui::TextureOptions::LINEAR)),
                    }
                }
            }
            let enrolling_now = matches!(&enroll, Some(e) if !e.done && e.error.is_none());
            if c.enabled && (enrolling_now || self.face_tex.is_some()) {
                if let (Some(tex), Some(pv)) = (&self.face_tex, &preview) {
                    ui.add_space(4.0);
                    let pw = 240.0;
                    let ph = (pw * pv.frame.h as f32 / pv.frame.w.max(1) as f32).clamp(120.0, 180.0);
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(pw, ph), Sense::hover());
                    let p = ui.painter_at(rect);
                    let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
                    p.image(tex.id(), rect, uv, Color32::WHITE);
                    for f in &pv.ov.faces {
                        let rr = Rect::from_two_pos(
                            egui::Pos2::new(rect.left() + f.x * rect.width(), rect.top() + f.y * rect.height()),
                            egui::Pos2::new(rect.left() + (f.x + f.w) * rect.width(), rect.top() + (f.y + f.h) * rect.height()),
                        );
                        let col = if f.known || enrolling_now { theme::GREEN } else { theme::AMBER };
                        p.rect_stroke(rr, 3.0, egui::Stroke::new(2.0f32, col));
                        if !f.label.is_empty() {
                            p.text(rr.left_top() - egui::vec2(0.0, 2.0), egui::Align2::LEFT_BOTTOM, &f.label, theme::semi(11.0), col);
                        }
                    }
                    let status_txt = if !pv.ov.faces.is_empty() {
                        ("Face detected", theme::GREEN)
                    } else {
                        ("No face in view", theme::AMBER)
                    };
                    let pill = Rect::from_min_size(rect.left_bottom() + egui::vec2(6.0, -22.0), egui::vec2(104.0, 18.0));
                    p.rect_filled(pill, 4.0, Color32::from_black_alpha(175));
                    p.text(pill.center(), egui::Align2::CENTER_CENTER, status_txt.0, theme::semi(10.5), status_txt.1);
                    ui.add_space(4.0);
                }
            }
            match &enroll {
                Some(e) if !e.done && e.error.is_none() => {
                    ui.label(RichText::new(&e.prompt).font(theme::semi(14.0)).color(theme::GREEN));
                    ui.add(egui::ProgressBar::new(e.progress).show_percentage().desired_width(260.0));
                    if ui.button("Stop").clicked() {
                        cam.send(CamCmd::CancelEnroll);
                    }
                }
                other => {
                    if let Some(e) = other {
                        if let Some(err) = &e.error {
                            ui.label(RichText::new(err).color(theme::AMBER));
                        } else if e.done {
                            ui.label(RichText::new(format!("Learned {}'s face.", e.name)).color(theme::GREEN));
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.enroll_name).hint_text("Name").desired_width(140.0));
                        let name = self.enroll_name.trim().to_string();
                        if ui.add_enabled(!name.is_empty(), egui::Button::new("Learn this face")).clicked() {
                            cam.send(CamCmd::Enroll(name));
                        }
                    });
                    ui.label(theme::muted("Sit about an arm's length from the camera in good light. It takes about ten seconds."));
                }
            }
        });

        section(ui, "Room smarts");
        if ui.checkbox(&mut c.learn_map, "Learn the room: doorways, walking paths and things that move on their own").changed() {
            *changed = true;
        }
        if ui.checkbox(&mut c.door_contact, "Treat the doorway like a door contact (an open door trips it even with nobody in view)").changed() {
            *changed = true;
        }
        if ui.checkbox(&mut c.auto_frame, "Zoom the picture in on whoever is moving (fixed cameras)").changed() {
            *changed = true;
        }
    }

    fn sound(&mut self, ui: &mut egui::Ui, cfg: &mut AppConfig, changed: &mut bool, view: &View, engine: &EngineHandle, audio: &AudioHandle) {
        if engine.lan.mode == crate::lan::Mode::Keypad {
            section(ui, "This keypad");
            *changed |= ui.add(egui::Slider::new(&mut cfg.sound.master, 0.0..=1.0).text("Overall volume")).changed();
            *changed |= ui.add(egui::Slider::new(&mut cfg.sound.keypad, 0.0..=1.0).text("Keypad tones")).changed();
            *changed |= ui.add(egui::Slider::new(&mut cfg.sound.siren, 0.0..=1.0).text("Siren volume")).changed();
            *changed |= ui.checkbox(&mut cfg.lan.siren, "Play the host siren here").changed();
            let devices = audio.devices();
            *changed |= audio_device_picker(ui, "Keypad output", &mut cfg.sound.keypad_output, "System default", &devices.outputs);
            *changed |= audio_device_picker(ui, "Siren output", &mut cfg.sound.siren_output, "Same as keypad", &devices.outputs);
            return;
        }
        if view.model == Model::Vista20p {
            section(ui, "Keypad trouble");
            *changed |= ui.checkbox(&mut cfg.sound.vista_trouble_sound, "Play repeating trouble beeps").changed();
            ui.label(theme::muted("Troubles still appear on the keypad and in history. Alarm sounds and entry warnings keep their own volume."));
        }
        let s = &mut cfg.sound;
        section(ui, "Audio outputs");
        let devices = audio.devices();
        for (label, default, output, siren) in [
            ("Keypad & voice", "System default", &mut s.keypad_output, false),
            ("Siren", "Same as keypad", &mut s.siren_output, true),
        ] {
            ui.horizontal_wrapped(|ui| {
                ui.label(label);
                *changed |= audio_device_picker(ui, label, output, default, &devices.outputs);
                if ui.small_button(if siren { "Test siren" } else { "Test keypad" }).clicked() {
                    if siren {
                        audio.send(AudioCmd::Preview { model: s.siren_model, warble: s.wave2_warble, ms: 3000 });
                    } else {
                        audio.test_keypad();
                    }
                }
            });
            let status = audio.output_status(siren);
            let online = if siren { audio.is_ok() } else { audio.keypad_ok() };
            if online {
                ui.label(theme::muted(status));
            } else {
                ui.label(RichText::new(if status.is_empty() { "Opening output…" } else { status.as_str() }).color(theme::AMBER));
            }
            if siren && audio.siren_covered() {
                ui.label(RichText::new("The siren's speaker isn't working, so the siren plays through Keypad & voice until it's back.").color(theme::AMBER));
            }
        }
        if s.master == 0.0 || s.siren == 0.0 {
            ui.label(RichText::new("The siren volume is muted in RoomGuard.").color(theme::AMBER));
        }
        if s.master == 0.0 || s.keypad == 0.0 {
            ui.label(RichText::new("The keypad volume is muted in RoomGuard.").color(theme::AMBER));
        } else if view.model == Model::Pc1832 && view.prog.buzzer == 0 {
            ui.label(RichText::new("The LCD keypad’s buzzer is off in its user settings. Test keypad still plays a tone.").color(theme::AMBER));
        }
        if audio.same_output() || (s.siren_output.is_some() && s.siren_output == s.keypad_output) {
            ui.label(RichText::new("Both selections are playing to the same device. Choose a specific speaker for Keypad & voice.").color(theme::AMBER));
        }
        ui.label(theme::muted("Place a dedicated speaker somewhere stable and ventilated, out of casual reach. Keep it clear of vents, fabrics, and exit paths. Test audibility from the rooms you want to cover."));

        section(ui, "Microphone");
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!view.mic_test_running, |ui| {
                *changed |= audio_device_picker(ui, "microphone", &mut s.microphone, "System default", &devices.inputs);
                if ui.small_button("Test microphone").clicked() {
                    engine.send(EngineMsg::TestMicrophone(s.microphone.clone()));
                }
            });
        });
        ui.label(theme::muted("The test records for 3 seconds and plays it through Keypad & voice. The VISTA keypad uses the same input for voice memos."));
        if !view.mic_test_status.is_empty() {
            ui.label(theme::muted(&view.mic_test_status));
        }

        section(ui, "Volume");
        egui::Grid::new("settings-volume").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
            for (label, v) in [("Everything", &mut s.master), ("Siren", &mut s.siren), ("Keypad", &mut s.keypad)] {
                ui.label(RichText::new(label).color(theme::MUTED));
                if ui.add(egui::Slider::new(v, 0.0..=1.0).show_value(false)).changed() {
                    *changed = true;
                }
                ui.label(theme::muted(format!("{}%", (*v * 100.0).round() as i32)));
                ui.end_row();
            }
        });
        section(ui, "Siren");
        for m in SirenModel::ALL {
            ui.horizontal(|ui| {
                if ui.radio_value(&mut s.siren_model, m, m.label()).changed() {
                    *changed = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Test").clicked() {
                        audio.send(AudioCmd::Preview { model: m, warble: s.wave2_warble, ms: 3000 });
                    }
                });
            });
            ui.indent(egui::Id::new(("siren-blurb", m)), |ui| {
                ui.label(theme::muted(m.blurb()));
            });
            ui.add_space(2.0);
        }
        if s.siren_model == SirenModel::Wave2F && ui.checkbox(&mut s.wave2_warble, "Wire the WAVE-2F to its warble (yelp) terminal instead of steady").changed() {
            *changed = true;
        }
        section(ui, "Communicator");
        if ui.checkbox(&mut s.line_audio, "Play the phone line sounds while the panel reports an alarm").changed() {
            *changed = true;
        }
        ui.label(theme::muted(
            "Every sound is synthesized live from physical models of the real acoustic hardware (re-entrant horn, motor impeller, ceramic piezo, and 10-inch steel gong).",
        ));
    }

    fn monitoring(&mut self, ui: &mut egui::Ui, cfg: &mut AppConfig, changed: &mut bool, view: &View, engine: &EngineHandle) {
        let o = &mut cfg.operator;
        section(ui, "Intrusion response");
        ui.horizontal(|ui| {
            *changed |= ui.selectable_value(&mut o.quiet_intrusion, false, "Use siren").changed();
            *changed |= ui.selectable_value(&mut o.quiet_intrusion, true, "Quiet intrusion alerts").changed();
        });
        if o.quiet_intrusion {
            ui.label(theme::muted("Burglary and tamper alarms stay quiet. Keypad tones and emergency alarms still work."));
            if !o.phone_alerts {
                ui.label(RichText::new("Phone alerts are off. Quiet alarms will only appear in RoomGuard.").color(theme::AMBER));
            }
        }
        ui.label(theme::muted("You can turn off the display while armed. Keep the computer awake and leave the keypad window focused to disarm with a wireless keyboard."));
        section(ui, "Phone alerts");
        if ui.checkbox(&mut o.phone_alerts, "Send alerts to my phone").changed() {
            *changed = true;
        }
        ui.label(theme::muted(
            "Install ntfy on your phone, subscribe using the QR code, then send a test. Confirm that it appears on your phone.",
        ));
        ui.add_space(4.0);
        ui.add_space(6.0);
        let url = NtfyCfg::from(o).topic_url();
        let avail = ui.available_width();
        ui.horizontal_top(|ui| {
            qr(ui, &url, 132.0);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.set_max_width((avail - 150.0).max(180.0));
                ui.label("Scan this with your phone, or subscribe in the ntfy app to:");
                ui.label(RichText::new(&o.ntfy_topic).font(theme::semi(13.5)).color(theme::GREEN));
                ui.label(theme::muted("Anyone who knows the topic name can read your alerts, so keep it private."));
            });
        });
        ui.add_space(6.0);
        ui.label("Phone alerts include alarms and keypad lockouts when enabled.");
        for (v, label) in [
            (&mut o.send_photos, "Include camera evidence when available"),
            (&mut o.heads_up_on_entry, "Door opens and your entry countdown starts"),
            (&mut o.unknown_person_alerts, "Unrecognized person detected while armed"),
            (&mut o.open_close_reports, "RoomGuard arms or disarms"),
            (&mut o.trouble_reports, "Camera, speaker, or power needs attention"),
        ] {
            if ui.checkbox(v, label).changed() {
                *changed = true;
            }
        }
        ui.add_space(4.0);
        ui.add_enabled_ui(o.send_photos && o.phone_alerts, |ui| {
            if ui.checkbox(&mut o.send_motion_gifs, "Send a short motion GIF for intrusion events").changed() {
                *changed = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Send a test alert").clicked() {
                engine.send(EngineMsg::TestNotify);
            }
            if !view.notify_test_status.is_empty() {
                ui.label(theme::muted(&view.notify_test_status));
            }
        });
        if !view.notify_status.is_empty() {
            ui.label(theme::muted(&view.notify_status));
        }
        ui.collapsing("Advanced ntfy setup", |ui| {
            egui::Grid::new("settings-ntfy").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Topic");
                ui.horizontal(|ui| {
                    if ui.add_sized([220.0, 24.0], egui::TextEdit::singleline(&mut o.ntfy_topic)).changed() {
                        *changed = true;
                    }
                    if ui.button("New topic").clicked() {
                        o.ntfy_topic = format!("roomguard-{}", util::random_token(14));
                        *changed = true;
                    }
                });
                ui.end_row();
                ui.label("Server");
                if ui.add_sized([220.0, 24.0], egui::TextEdit::singleline(&mut o.ntfy_server)).changed() {
                    *changed = true;
                }
                ui.end_row();
                ui.label("Access token");
                if ui.add_sized([220.0, 24.0], egui::TextEdit::singleline(&mut o.ntfy_token).password(true).hint_text("only for a private server")).changed() {
                    *changed = true;
                }
                ui.end_row();
            });
        });
        ui.collapsing("Simulated operator", |ui| {
            if ui.checkbox(&mut o.enabled, "Simulate a monitoring center that messages and calls you about alarms").changed() {
                *changed = true;
            }
            egui::Grid::new("settings-operator").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Operator's name");
                if ui.add_sized([180.0, 24.0], egui::TextEdit::singleline(&mut o.operator_name)).changed() {
                    *changed = true;
                }
                ui.end_row();
                ui.label("Passcode");
                ui.horizontal(|ui| {
                    ui.add_sized([180.0, 24.0], egui::TextEdit::singleline(&mut self.new_pass).password(true).hint_text(if o.has_passcode() { "set, type to change" } else { "not set" }));
                    if ui.add_enabled(self.new_pass.trim().len() >= 3, egui::Button::new("Save")).clicked() {
                        o.set_passcode(&self.new_pass);
                        self.new_pass.clear();
                        *changed = true;
                    }
                });
                ui.end_row();
            });
            ui.label(theme::muted("The practice call and dispatch stay inside RoomGuard."));

        });

    }

    fn updates(&mut self, ui: &mut egui::Ui, cfg: &mut AppConfig, changed: &mut bool, updater: &Updater, can_restart: bool) {
        section(ui, "Release channel");
        if let Some(build) = crate::update::experimental_build() {
            ui.label(format!("Experimental build {build}"));
        } else {
            let channel = if crate::update::beta_build() { "Beta" } else { "Stable" };
            ui.label(format!("{channel} version {}", env!("CARGO_PKG_VERSION")));
        }
        if ui.checkbox(&mut cfg.check_updates, "Check for updates when RoomGuard starts").changed() {
            *changed = true;
        }
        let state = updater.state();
        let busy = matches!(state, UpdateState::Checking | UpdateState::Downloading { .. });
        if ui.add_enabled(!busy, egui::Button::new("Check now")).clicked() {
            updater.check(ui.ctx());
        }
        match state {
            UpdateState::Idle => {}
            UpdateState::Checking => {
                ui.label(theme::muted("Checking..."));
            }
            UpdateState::UpToDate => {
                ui.label(RichText::new("You're up to date.").color(theme::GREEN));
            }
            UpdateState::NoRepo => {
                ui.label(theme::muted("This copy wasn't built by the release workflow, so it doesn't know where updates come from."));
            }
            UpdateState::Failed(e) => {
                ui.label(RichText::new(format!("Couldn't check: {}", e)).color(theme::AMBER));
            }
            UpdateState::Available(rel) => {
                ui.label(RichText::new(format!("Version {} is available.", rel.version)).font(theme::semi(14.0)));
                egui::ScrollArea::vertical().id_salt("release-notes").max_height(180.0).show(ui, |ui| {
                    ui.label(if rel.notes.trim().is_empty() { "No release notes." } else { rel.notes.as_str() });
                });
                ui.horizontal(|ui| {
                    if super::accent_button(ui, "Download and install", theme::GREEN).clicked() {
                        updater.install(ui.ctx());
                    }
                    if ui.button("Open the release page").clicked() {
                        let _ = open::that(&rel.page);
                    }
                });
            }
            UpdateState::Downloading { got, total } => {
                let frac = if total > 0 { got as f32 / total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).show_percentage().desired_width(260.0));
            }
            UpdateState::Ready(msg) => {
                ui.label(RichText::new(msg).color(theme::GREEN));
                if !cfg!(target_os = "macos") {
                    let response = ui.add_enabled(can_restart, egui::Button::new("Restart now"));
                    if response.clicked() {
                        self.restart = true;
                    }
                    response.on_disabled_hover_text("Disarm or clear the active alarm before restarting.");
                }
            }
        }
    }

    fn about(&mut self, ui: &mut egui::Ui, view: &View, engine: &EngineHandle) {
        section(ui, "RoomGuard");
        let mut version = format!("Version {}", env!("CARGO_PKG_VERSION"));
        if let Some(build) = crate::update::experimental_build() {
            version.push_str(&format!(" · Experimental {build}"));
        }
        let version_row = ui.add_enabled(
            !view.protection_active() && engine.lan.mode != crate::lan::Mode::Keypad,
            egui::Button::new(version).min_size(egui::vec2(148.0, 30.0)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Tap five times to open Installer")
        .on_disabled_hover_text("Disarm before opening Installer");
        if version_row.clicked() && self.installer.requested.is_none() && self.installer.unlocked.is_none() {
            self.installer.taps += 1;
            if self.installer.taps == 5 {
                self.installer.requested = Some(view.model);
                self.installer.focus = true;
            }
        }
        let progress = if self.installer.taps == 0 {
            "Tap five times to open Installer".into()
        } else {
            format!("Installer unlock  {}/5", self.installer.taps)
        };
        ui.label(theme::muted(progress));
        if self.installer.requested == Some(view.model) {
            ui.group(|ui| {
                ui.label(theme::heading("Unlock Installer"));
                ui.label("Enter this panel’s master code.");
                let pending = self.installer.reply.is_some();
                let field = ui.add_enabled(!pending, egui::TextEdit::singleline(&mut self.installer.code)
                    .password(true).char_limit(6).hint_text("Master code"));
                if self.installer.focus {
                    field.request_focus();
                    self.installer.focus = false;
                }
                let submit = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let ready = !pending && !self.installer.code.is_empty();
                if ui.add_enabled(ready, egui::Button::new("Unlock")).clicked() || (ready && submit) {
                    let (send, receive) = mpsc::channel();
                    engine.send(EngineMsg::UnlockInstaller { model: view.model, code: std::mem::take(&mut self.installer.code), reply: send });
                    self.installer.reply = Some(receive);
                    self.installer.error = None;
                }
                if ui.small_button("Cancel").clicked() {
                    self.lock_installer();
                }
                if let Some(error) = self.installer.error {
                    ui.label(RichText::new(error).color(theme::AMBER));
                }
            });
        }
        ui.label("Copyright 2026 Kaushal Bhingaradia. Licensed under the Apache License 2.0.");
        ui.add_space(6.0);
        ui.label(theme::muted(
            "RoomGuard emulates how the classic PC1550 (RmG Classic) and PC1832 (GuardSeries) alarm panels behave. It isn't made by, endorsed by or affiliated with any hardware manufacturer. All keypad graphics are rendered procedurally in code.",
        ));
        section(ui, "Built with");
        for line in [
            "Inter typeface, SIL Open Font License 1.1",
            "OpenMMLab RTMDet-Nano and RTMPose-Tiny (Apache 2.0) via tract-onnx",
            "OpenCV's LBP frontal face cascade, see NOTICE",
            "egui and eframe, MIT or Apache 2.0",
            "nokhwa, cpal, ureq and other Rust crates, see Cargo.toml",
        ] {
            ui.label(theme::muted(line));
        }
        ui.add_space(6.0);
        if ui.button("Open the log file").clicked() {
            let _ = open::that(util::data_dir().join("roomguard.log"));
        }
    }
}
