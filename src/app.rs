//! The main window: status bar on top, camera and zones on the left, the
//! keypad on its wall in the middle, the monitoring center on the right.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::audio::{self, AudioCmd, AudioHandle};
use crate::autostart;
use crate::config::{AppConfig, NRect};
use crate::engine::panel::PanelSave;
use crate::engine::types::{ChatFrom, ChatMsg, EvKind, EventRow, Key, Model, StatusKind};
use crate::engine::{self, EngineHandle, EngineMsg, View};
use crate::keypads::{self, KeyInput};
use crate::notify;
use crate::paint;
use crate::png;
use crate::theme;
use crate::update::{self, UpdateState, Updater};
use crate::util;
use crate::views;
use crate::views::camera::CameraView;
use crate::views::events::EventsView;
use crate::views::operator::OperatorView;
use crate::views::settings::SettingsView;
use crate::views::setup::SetupView;
use crate::vision::{self, CameraHandle};

pub fn window_icon() -> egui::IconData {
    egui::IconData { rgba: include_bytes!("../assets/icon/icon-128.rgba").to_vec(), width: 128, height: 128 }
}

/// Screenshot mode runs in a throwaway data folder with the demo camera and
/// a little history, so the README pictures look like a lived in install.
pub fn prepare_demo_data() {
    let dir = std::env::temp_dir().join(format!("roomguard-demo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    std::env::set_var("ROOMGUARD_DATA_DIR", &dir);
    let mut cfg = AppConfig::default();
    cfg.setup_done = true;
    cfg.admin_name = "Kaushal".to_string();
    cfg.model = Model::Pc1832;
    cfg.camera.device = vision::DEMO_DEVICE;
    cfg.camera.mirror = false;
    cfg.camera.faces = false;
    cfg.camera.doorway = Some(NRect::new(0.10, 0.29, 0.19, 0.66));
    cfg.check_updates = false;
    cfg.keep_awake = false;
    cfg.sound.master = 0.0;
    cfg.operator.set_passcode("blue");
    cfg.save();
    let now = util::now_ms();
    let day = 86_400_000i64;
    let mut panel = PanelSave::fresh(Model::Pc1832);
    panel.ee.sections.insert("005.01".to_string(), "005045012".to_string());
    for (ago, kind, text) in [
        (day * 2, EvKind::Arm, "Armed away by master code (Kaushal)"),
        (day * 2 - 3_600_000, EvKind::Disarm, "Disarmed by master code (Kaushal)"),
        (day, EvKind::Trouble, "Trouble: AC failure"),
        (day - 900_000, EvKind::Restore, "Trouble restored: AC failure"),
        (5_400_000, EvKind::Camera, "Door opened (seen by the camera)"),
        (5_390_000, EvKind::Camera, "Door closed (seen by the camera)"),
    ] {
        panel.events.push(EventRow { ts: now - ago, kind, text: text.to_string(), cid: 0, qual: '\0', zu: 0, is_user: false });
    }
    util::save_json(&dir.join("panel-pc1832.json"), &panel);
    let chat = vec![
        ChatMsg { from: ChatFrom::System, text: "Signal received: E301 AC Loss".to_string(), ts: now - day, photo: None },
        ChatMsg {
            from: ChatFrom::Operator,
            text: "Hi Kaushal, your panel just reported a trouble: ac failure. Nothing is in alarm, but you'll want to take a look.".to_string(),
            ts: now - day + 4_000,
            photo: None,
        },
        ChatMsg { from: ChatFrom::System, text: "Signal received: R301 AC Loss".to_string(), ts: now - day + 900_000, photo: None },
    ];
    util::save_json(&dir.join("operator.json"), &serde_json::json!({ "chat": chat }));
}

struct Shots {
    dir: PathBuf,
    stage: u8,
    start: Option<f64>,
    mark: f64,
    awaiting: Option<&'static str>,
}

enum ShotAct {
    Nothing,
    Shoot,
    Model(Model, u8),
    Arm,
    Settings,
    Quit,
}

#[derive(Clone, Copy)]
enum Icon {
    Gear,
    Sun,
    Moon,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dock {
    Zones,
    Activity,
}

const WIDE_LAYOUT: f32 = 1280.0;

pub struct RoomGuardApp {
    cfg: AppConfig,
    engine: EngineHandle,
    audio: AudioHandle,
    cam: CameraHandle,
    updater: Updater,
    input: KeyInput,
    camera_view: CameraView,
    operator_view: OperatorView,
    events_view: EventsView,
    settings: SettingsView,
    setup: Option<SetupView>,
    lights: f32,
    save_at: Option<Instant>,
    applied_autostart: bool,
    close_dialog: bool,
    close_code: String,
    close_error: String,
    close_focus: bool,
    closing: bool,
    shut: bool,
    right_tab: u8,
    compact_dock: Option<Dock>,
    saw_call: bool,
    update_dismissed: bool,
    want_restart: bool,
    start_minimized: bool,
    shots: Option<Shots>,
    keypad_export: Option<keypads::export::Export>,
    /// Everything was erased; nothing may be saved again before restarting.
    wiped: bool,
    /// True once the automatic fresh empty-room calibration for this app launch has started.
    startup_calib_started: bool,
    /// Camera source and power state used to restart calibration if needed.
    last_cam_source: (u32, bool),
}

fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    let resp = resp.on_hover_text(tip);
    let hovered = resp.hovered();
    let p = ui.painter();
    let emphasis = ui.ctx().animate_bool_responsive(resp.id, hovered || resp.has_focus());
    let bg = paint::mix(theme::BG, theme::CARD_HI, emphasis);
    if emphasis > 0.0 {
        p.rect_filled(rect, 8.0, bg);
    }
    let c = rect.center();
    let col = if hovered { theme::TEXT } else { theme::MUTED };
    match icon {
        Icon::Gear => paint::icon_gear(p, c, 20.0, col),
        Icon::Sun => paint::icon_sun(p, c, 20.0, theme::AMBER),
        Icon::Moon => paint::icon_moon(p, c, 20.0, col, bg),
    }
    resp
}

fn brand(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::hover());
    let p = ui.painter();
    paint::grad_rrect(p, rect, 7.0, Color32::from_rgb(0xEE, 0xE9, 0xDC), Color32::from_rgb(0xCF, 0xC8, 0xB8), None);
    let lights = [theme::GREEN, theme::RED, theme::AMBER];
    for (i, c) in lights.iter().enumerate() {
        p.circle_filled(Pos2::new(rect.left() + 8.0 + i as f32 * 6.0, rect.top() + 8.5), 2.0, *c);
    }
    for row in 0..2 {
        for col in 0..3 {
            let min = Pos2::new(rect.left() + 6.0 + col as f32 * 6.0, rect.top() + 14.0 + row as f32 * 5.5);
            p.rect_filled(Rect::from_min_size(min, Vec2::new(4.0, 3.5)), 1.0, Color32::from_rgb(0x8A, 0x83, 0x75));
        }
    }
    ui.label(RichText::new("RoomGuard").font(theme::semi(17.0)).color(theme::TEXT));
}

fn status_details(view: &View, quiet_intrusion: bool) -> String {
    let mut details = Vec::new();
    if let Some((false, error)) = &view.home.service_notice {
        details.push(error.as_str());
    }
    if view.panel_link != crate::home_assistant::PanelLink::Independent && !view.physical_unavailable {
        details.push(if view.panel_link == crate::home_assistant::PanelLink::TwoWay { "Two-way panel" } else { "Linked panel" });
    }
    if view.armed && quiet_intrusion {
        details.push("Quiet intrusion");
    }
    if !view.status_detail.is_empty() {
        details.push(&view.status_detail);
    }
    details.join(" · ")
}

fn panel_status(ui: &mut egui::Ui, view: &View, details: &str) {
    let width = ui.available_width();
    let title_font = theme::semi(15.0);
    let title_height = ui.fonts(|fonts| fonts.row_height(&title_font)).max(10.0);
    let detail = (!details.is_empty()).then(|| {
        let mut job = egui::text::LayoutJob::simple(details.to_owned(), theme::regular(13.0), theme::MUTED, width);
        job.wrap.max_rows = 2;
        ui.fonts(|fonts| fonts.layout_job(job))
    });
    let height = title_height + detail.as_ref().map_or(0.0, |galley| galley.size().y + 1.0);
    ui.allocate_ui_with_layout(Vec2::new(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let color = views::status_color(view.status);
        ui.allocate_ui_with_layout(Vec2::new(width, title_height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let (light, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            if view.bell || view.status == StatusKind::Entry {
                paint::glow(ui.painter(), light.center(), 10.0, paint::alpha(color, 0.42));
            }
            ui.painter().circle_filled(light.center(), 3.5, color);
            ui.add(egui::Label::new(RichText::new(&view.status_title).font(title_font).color(color)).truncate())
                .on_hover_text(&view.status_title);
        });
        if let Some(detail) = detail {
            ui.label(detail).on_hover_text(details);
        }
    });
}

impl RoomGuardApp {
    pub fn new(cc: &eframe::CreationContext<'_>, shots: Option<PathBuf>, minimized: bool, export: Option<PathBuf>) -> Self {
        theme::install(&cc.egui_ctx);
        let cfg = AppConfig::load();
        let ctx = cc.egui_ctx.clone();
        let audio = audio::start();
        let (tx, rx) = mpsc::channel();
        let notify = notify::start(tx.clone());
        let mut camera_cfg = cfg.camera.clone();
        if cfg.lan.mode == crate::lan::Mode::Keypad {
            camera_cfg.faces = false;
            camera_cfg.face_disarm = false;
            camera_cfg.enabled &= cfg.lan.share_camera;
        }
        let cam = vision::start(camera_cfg, tx.clone(), ctx.clone());
        let engine = engine::start(cfg.clone(), tx, rx, audio.clone(), cam.clone(), notify, ctx.clone());
        let updater = Updater::new();
        if cfg.check_updates && cfg.setup_done && shots.is_none() && export.is_none() {
            updater.check(&ctx);
        }
        let setup = if cfg.setup_done || cfg.lan.mode == crate::lan::Mode::Keypad { None } else { Some(SetupView::new(&cfg)) };
        let lights = if cfg.ui.lights_on { 1.0 } else { 0.0 };
        let right_tab = cfg.ui.right_tab.min(1);
        let applied_autostart = autostart::is_enabled();
        let last_cam_source = (cfg.camera.device, cfg.camera.enabled);
        RoomGuardApp {
            cfg,
            engine,
            audio,
            cam,
            updater,
            input: KeyInput::default(),
            camera_view: CameraView::default(),
            operator_view: OperatorView::default(),
            events_view: EventsView::default(),
            settings: SettingsView::default(),
            setup,
            lights,
            save_at: None,
            applied_autostart,
            close_dialog: false,
            close_code: String::new(),
            close_error: String::new(),
            close_focus: false,
            closing: false,
            shut: false,
            right_tab,
            compact_dock: None,
            saw_call: false,
            update_dismissed: false,
            want_restart: false,
            start_minimized: minimized,
            shots: shots.map(|dir| Shots { dir, stage: 0, start: None, mark: 0.0, awaiting: None }),
            keypad_export: export.map(keypads::export::Export::new),
            wiped: false,
            startup_calib_started: false,
            last_cam_source,
        }
    }

    /// Erases everything and restarts into the setup wizard.
    fn start_fresh(&mut self, ctx: &egui::Context) {
        util::log("starting over: erasing everything and restarting");
        self.save_at = None;
        self.closing = true;
        self.shutdown();
        self.wiped = true;
        if self.applied_autostart {
            let _ = autostart::set(false);
        }
        util::wipe_data();
        update::relaunch();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn push_cfg(&mut self) {
        let source = (self.cfg.camera.device, self.cfg.camera.enabled);
        if source != self.last_cam_source {
            self.last_cam_source = source;
            self.startup_calib_started = false;
        }
        self.engine.send(EngineMsg::Config(Box::new(self.cfg.clone())));
        self.save_at = Some(Instant::now() + Duration::from_millis(700));
        if self.shots.is_none() && self.cfg.autostart != self.applied_autostart {
            match autostart::set(self.cfg.autostart) {
                Ok(()) => self.applied_autostart = self.cfg.autostart,
                Err(e) => {
                    util::log(&format!("couldn't change the open at sign in setting: {}", e));
                    self.applied_autostart = self.cfg.autostart;
                }
            }
        }
    }

    fn shutdown(&mut self) {
        if self.shut {
            return;
        }
        self.shut = true;
        self.cfg.ui.right_tab = self.right_tab;
        if self.shots.is_none() {
            self.cfg.save();
        }
        // The engine saves the panel and tells the camera to stop. Then wait
        // for the camera to save its room map, and for every queued save to
        // reach the disk, before the window goes away.
        self.engine.shutdown();
        self.cam.send(vision::CamCmd::Shutdown);
        self.cam.wait_stopped(Duration::from_secs(2));
        util::flush_saves(Duration::from_secs(4));
    }

    fn verify_code(&mut self) -> bool {
        let code = std::mem::take(&mut self.close_code);
        let (tx, rx) = mpsc::channel();
        self.engine.send(EngineMsg::VerifyCode { code, reply: tx });
        rx.recv_timeout(Duration::from_millis(800)).unwrap_or(false)
    }

    fn top_bar(&mut self, ctx: &egui::Context, view: &View, layout_locked: bool, changed: &mut bool) {
        let compact = ctx.screen_rect().width() < WIDE_LAYOUT;
        let network_keypad = self.engine.lan.mode == crate::lan::Mode::Keypad;
        let details = status_details(view, self.cfg.operator.quiet_intrusion && !network_keypad);
        let details_below = compact && !details.is_empty() && !layout_locked && !self.cfg.ui.keypad_only;
        let row_height = if details_below { 40.0 } else { 62.0 };
        egui::TopBottomPanel::top("top-bar")
            .exact_height(62.0)
            .frame(egui::Frame::none().fill(theme::BG).inner_margin(egui::Margin::symmetric(16.0, 0.0)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), row_height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    brand(ui);
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if layout_locked {
                            let message = if view.following_panel { "Layout locked · Disarm at panel" } else { "Layout locked · Disarm to unlock" };
                            ui.label(RichText::new(message).color(theme::AMBER));
                        } else if self.cfg.ui.keypad_only {
                            if ui.button("Exit keypad view").clicked() {
                                self.cfg.ui.keypad_only = false;
                                *changed = true;
                            }
                        } else {
                            if icon_button(ui, Icon::Gear, "Settings").clicked() {
                                self.settings.open = !self.settings.open;
                            }
                            ui.menu_button("Layout", |ui| {
                                let prefs = &mut self.cfg.ui;
                                *changed |= ui.checkbox(&mut prefs.show_camera_sidebar, "Camera & zones").changed();
                                if !network_keypad {
                                    *changed |= ui.checkbox(&mut prefs.show_monitoring_sidebar, "Monitoring & history").changed();
                                }
                                ui.separator();
                                *changed |= ui.checkbox(&mut prefs.lock_layout_while_armed, "Lock keypad view when armed").changed();
                                if ui.button("Keypad only").clicked() {
                                    prefs.keypad_only = true;
                                    self.settings.open = false;
                                    *changed = true;
                                    ui.close_menu();
                                }
                            });
                            let on = self.cfg.ui.lights_on;
                            let tip = if on { "Turn the room lights off" } else { "Turn the room lights on" };
                            if icon_button(ui, if on { Icon::Sun } else { Icon::Moon }, tip).clicked() {
                                self.cfg.ui.lights_on = !on;
                                *changed = true;
                            }
                            let cover = match view.model {
                                Model::Pc1550 => &mut self.cfg.ui.door_open_1550,
                                Model::Pc1832 => &mut self.cfg.ui.door_open_5500,
                                Model::Vista20p => &mut self.cfg.ui.door_open_6160,
                            };
                            if ui.button(if *cover { "Close cover" } else { "Open cover" }).clicked() {
                                *cover = !*cover;
                                self.audio.send(AudioCmd::Click);
                                *changed = true;
                            }
                            if !network_keypad {
                                self.model_control(ui, view, compact, changed);
                            } else if !compact {
                                ui.label(theme::muted("Network keypad"));
                            }
                            if compact {
                                for (dock, label, visible) in [
                                    (Dock::Activity, "Activity", self.cfg.ui.show_monitoring_sidebar && !network_keypad),
                                    (Dock::Zones, "Zones", self.cfg.ui.show_camera_sidebar),
                                ] {
                                    if visible && ui.selectable_label(self.compact_dock == Some(dock), label).clicked() {
                                        self.compact_dock = (self.compact_dock != Some(dock)).then_some(dock);
                                    }
                                }
                            }
                        }
                        // Lay out the controls first so the status can use the entire gap.
                        ui.add_space(12.0);
                        panel_status(ui, view, if details_below { "" } else { &details });
                    });
                });
                if details_below {
                    ui.add(egui::Label::new(theme::muted(&details)).truncate()).on_hover_text(&details);
                }
            });
        if view.ha_external_siren {
            egui::TopBottomPanel::top("external-siren")
                .frame(egui::Frame::none().fill(paint::mix(theme::PANEL, theme::RED, 0.12))
                    .inner_margin(egui::Margin::symmetric(16.0, 7.0)))
                .show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Home Assistant siren is active").color(theme::RED));
                        if views::accent_button(ui, "Silence siren", theme::RED).clicked() {
                            self.engine.send(EngineMsg::SilenceHaSiren);
                        }
                    });
                });
        }
    }

    fn model_control(&mut self, ui: &mut egui::Ui, view: &View, compact: bool, changed: &mut bool) {
        let models = [
            (Model::Pc1550, "LED keypad"),
            (Model::Pc1832, "LCD keypad"),
            (Model::Vista20p, "Voice keypad"),
        ];
        let previous = self.cfg.model;
        let protected = view.protection_active();
        ui.add_enabled_ui(!protected, |ui| {
            if compact {
                let label = models.iter().find(|(model, _)| *model == previous).map_or("Keypad", |(_, label)| *label);
                ui.menu_button(label, |ui| {
                    for (model, label) in models {
                        if ui.selectable_value(&mut self.cfg.model, model, label).clicked() {
                            ui.close_menu();
                        }
                    }
                });
            } else {
                egui::Frame::none().fill(theme::PANEL).rounding(9.0).inner_margin(egui::Margin::same(3.0)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for (model, label) in models.into_iter().rev() {
                        let selected = self.cfg.model == model;
                        if ui.add(egui::Button::new(label)
                            .fill(if selected { theme::SELECTED } else { Color32::TRANSPARENT })
                            .stroke(Stroke::NONE)).clicked()
                        {
                            self.cfg.model = model;
                        }
                    }
                });
            }
        }).response.on_disabled_hover_text("Disarm or clear the active alarm to switch panels");
        *changed |= previous != self.cfg.model;
    }

    fn network_zones(&mut self, ctx: &egui::Context, view: &View, changed: &mut bool) {
        let width = (ctx.screen_rect().width() * 0.23).clamp(270.0, 328.0);
        egui::SidePanel::left("network-zones").exact_width(width).resizable(false)
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::same(12.0)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.label(theme::heading("Host zones"));
                    ui.add_space(5.0);
                    for zone in &view.zones {
                        if zone.kind == crate::engine::types::ZoneKind::Null { continue; }
                        let (status, color) = if zone.alarm { ("Alarm", theme::RED) }
                        else if zone.fault || zone.tamper { ("Trouble", theme::AMBER) }
                        else if zone.bypassed { ("Bypassed", theme::AMBER) }
                        else if zone.open { ("Open", theme::AMBER) }
                        else { ("Closed", theme::GREEN) };
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{:02}", zone.num)).color(theme::MUTED).size(12.0));
                            let name_width = (ui.available_width() - 83.0).max(60.0);
                            ui.allocate_ui(egui::vec2(name_width, 0.0), |ui| {
                                ui.set_max_width(name_width);
                                ui.add(egui::Label::new(&zone.label).truncate()).on_hover_text(&zone.label);
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                views::chip(ui, status, color);
                            });
                        });
                    }
                    if self.cfg.lan.share_camera && self.cfg.camera.enabled {
                        ui.separator();
                        self.camera_view.ui(ui, &self.cam, &mut self.cfg.camera, view, changed, self.cfg.ui.show_motion, self.cfg.ui.show_tracks);
                    }
                });
            });
    }

    fn left_panel(&mut self, ctx: &egui::Context, view: &View, changed: &mut bool) {
        let panel_w = (ctx.screen_rect().width() * 0.23).clamp(288.0, 352.0);
        let inner_w = panel_w - 24.0;
        egui::SidePanel::left("left-panel")
            .exact_width(panel_w)
            .resizable(false)
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::same(12.0)))
            .show(ctx, |ui| {
                ui.set_max_width(inner_w);
                egui::ScrollArea::vertical().id_salt("left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                    let content_w = (ui.available_width() - 2.0).min(inner_w);
                    ui.set_max_width(content_w);
                    theme::card().show(ui, |ui| {
                        let cw = (content_w - 24.0).max(200.0);
                        ui.set_width(cw);
                        ui.set_max_width(cw);
                        self.camera_view.ui(ui, &self.cam, &mut self.cfg.camera, view, changed, self.cfg.ui.show_motion, self.cfg.ui.show_tracks);
                    });
                    ui.add_space(10.0);
                    theme::card().show(ui, |ui| {
                        let cw = (content_w - 24.0).max(200.0);
                        ui.set_width(cw);
                        ui.set_max_width(cw);
                        if let Some(z) = views::sensors::ui(ui, view, &self.cfg.camera, &self.engine) {
                            self.camera_view.start_draw_zone(z);
                        }
                    });
                });
            });
    }

    fn right_panel(&mut self, ctx: &egui::Context, view: &View) {
        let panel_w = (ctx.screen_rect().width() * 0.205).clamp(262.0, 320.0);
        let inner_w = panel_w - 24.0;
        egui::SidePanel::right("right-panel")
            .exact_width(panel_w)
            .resizable(false)
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::same(12.0)))
            .show(ctx, |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal(|ui| {
                    for (i, name) in ["Monitoring", "History"].iter().enumerate() {
                        let label = if i == 0 && view.call.is_some() { format!("{}  \u{2022}", name) } else { name.to_string() };
                        if ui.selectable_label(self.right_tab == i as u8, label).clicked() {
                            self.right_tab = i as u8;
                        }
                    }
                });
                ui.add_space(10.0);
                ui.separator();
                if self.right_tab == 0 {
                    self.operator_view.ui(ui, view, &self.engine, &self.cfg.operator.operator_name, self.cfg.operator.phone_alerts);
                } else {
                    self.events_view.ui(ui, view, &self.engine);
                }
            });
    }

    fn can_restart(&self, view: &View) -> bool {
        self.engine.lan.mode == crate::lan::Mode::Keypad || !view.protection_active()
    }

    /// The update banner along the top of the wall. Returns the height it uses.
    fn update_banner(&mut self, ctx: &egui::Context, rect: Rect, can_restart: bool) -> f32 {
        if self.update_dismissed || self.shots.is_some() {
            return 0.0;
        }
        let state = self.updater.state();
        let (text, kind) = match &state {
            UpdateState::Available(rel) if rel.version != self.cfg.skipped_version => (format!("RoomGuard {} is available", rel.version), 1),
            UpdateState::Downloading { got, total } => {
                let pct = if *total > 0 { format!(", {}%", got * 100 / total) } else { String::new() };
                (format!("Downloading the update{}", pct), 0)
            }
            UpdateState::Ready(msg) => (msg.clone(), 2),
            _ => return 0.0,
        };
        let width = (rect.width() - 32.0).max(260.0);
        egui::Area::new(egui::Id::new("update-banner")).fixed_pos(rect.min + Vec2::new(16.0, 12.0)).show(ctx, |ui| {
            egui::Frame::none()
                .fill(theme::CARD)
                .rounding(8.0)
                .stroke(Stroke::new(1.0f32, theme::LINE))
                .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                .show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    ui.horizontal(|ui| {
                        let actions = match kind { 1 => 225.0, 2 => 174.0, _ => 0.0 };
                        let label_width = (ui.available_width() - actions).max(80.0);
                        ui.allocate_ui(egui::vec2(label_width, 0.0), |ui| {
                            ui.set_max_width(label_width);
                            ui.add(egui::Label::new(RichText::new(&text).color(theme::TEXT)).truncate()).on_hover_text(&text);
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match (kind, &state) {
                            (1, UpdateState::Available(rel)) => {
                                if ui.button("Later").clicked() {
                                    self.update_dismissed = true;
                                }
                                if ui.button("Skip").clicked() {
                                    self.cfg.skipped_version = rel.version.clone();
                                    self.update_dismissed = true;
                                    self.save_at = Some(Instant::now());
                                }
                                if views::accent_button(ui, "Update now", theme::GREEN).clicked() {
                                    self.updater.install(ui.ctx());
                                }
                            }
                            (2, _) => {
                                if ui.button("Later").clicked() {
                                    self.update_dismissed = true;
                                }
                                if !cfg!(target_os = "macos") {
                                    let response = ui.add_enabled(can_restart, egui::Button::new("Restart now"));
                                    if response.clicked() {
                                        self.want_restart = true;
                                    }
                                    response.on_disabled_hover_text("Disarm or clear the active alarm before restarting.");
                                }
                            }
                            _ => {}
                        });
                    });
                });
        });
        56.0
    }

    fn face_entry_banner(&self, ctx: &egui::Context, view: &View) {
        if view.status != StatusKind::Entry {
            return;
        }
        let prompt = self.cam.shared.lock().ok().and_then(|shared| shared.face_prompt);
        if let Some(prompt) = prompt {
            egui::TopBottomPanel::top("face-entry-prompt").show(ctx, |ui| {
                ui.label(RichText::new(prompt.text()).color(theme::AMBER));
            });
        }
    }

    fn trouble_banner(&mut self, ctx: &egui::Context, view: &View, changed: &mut bool) {
        let Some(first) = view.vista_trouble_details.first() else {
            return;
        };
        let audible = self.cfg.sound.vista_trouble_sound;
        let caption = if audible { "Keypad trouble" } else { "Keypad trouble · muted" };
        egui::TopBottomPanel::top("vista-trouble").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(caption).color(theme::AMBER));
                ui.label(first).on_hover_text(view.vista_trouble_details.join("\n"));
                if view.vista_trouble_details.len() > 1 {
                    ui.label(theme::muted(format!("+{}", view.vista_trouble_details.len() - 1)))
                        .on_hover_text(view.vista_trouble_details.join("\n"));
                }
                let label = if audible { "Mute trouble beeps" } else { "Play trouble beeps" };
                if !view.armed && ui.small_button(label).clicked() {
                    self.cfg.sound.vista_trouble_sound = !audible;
                    *changed = true;
                }
            });
        });
    }

    fn wall(&mut self, ui: &mut egui::Ui, view: &View, t: f64, keypad_only: bool, changed: &mut bool) {
        let rect = ui.max_rect();
        let p = ui.painter().clone();
        let l = self.lights;
        let top = paint::mix(Color32::from_rgb(31, 35, 33), Color32::from_rgb(228, 223, 211), l);
        let bottom = paint::mix(Color32::from_rgb(19, 22, 21), Color32::from_rgb(192, 186, 171), l);
        paint::grad_rrect(&p, rect, 0.0, top, bottom, None);
        if l > 0.02 {
            paint::glow(&p, rect.center_top() + egui::vec2(0.0, rect.height() * 0.30),
                rect.width().max(rect.height()) * 0.73, paint::alpha(Color32::WHITE, 0.36 * l));
        }
        let banner = if keypad_only { 0.0 } else { self.update_banner(ui.ctx(), rect, self.can_restart(view)) };
        let footer = if keypad_only { 7.0 } else { 42.0 };
        let area = Rect::from_min_max(
            Pos2::new(rect.left() + 8.0, rect.top() + banner + 10.0),
            Pos2::new(rect.right() - 8.0, rect.bottom() - footer),
        );
        let toggled = match view.model {
            Model::Pc1550 => keypads::classic::draw(ui, area, view, &mut self.input, &self.engine, &self.audio, l, t),
            Model::Pc1832 => keypads::lcd::draw(ui, area, view, &mut self.input, &self.engine, &self.audio, l, t),
            Model::Vista20p => keypads::vista::draw(ui, area, view, &mut self.input, &self.engine, &self.audio, l, t),
        };
        if toggled {
            match view.model {
                Model::Pc1550 => self.cfg.ui.door_open_1550 = !self.cfg.ui.door_open_1550,
                Model::Pc1832 => self.cfg.ui.door_open_5500 = !self.cfg.ui.door_open_5500,
                Model::Vista20p => self.cfg.ui.door_open_6160 = !self.cfg.ui.door_open_6160,
            }
            self.audio.send(AudioCmd::Click);
            *changed = true;
        }

        if !keypad_only {
            self.wall_footer(ui, rect, view);
        }
        if view.bell {
            let a = ((t * 3.5).sin() * 0.5 + 0.5) as f32;
            p.rect_stroke(rect.shrink(1.5), 0.0, Stroke::new(3.0, paint::alpha(theme::RED, 0.55 + 0.38 * a)));
        }
    }

    fn wall_footer(&self, ui: &mut egui::Ui, rect: Rect, view: &View) {
        let (label, keys) = match view.model {
            Model::Pc1550 => ("Classic LED", "Use 0–9, * and #. Hold F, A or P for an emergency key."),
            Model::Pc1832 => ("GuardSeries LCD", "Use 0–9, * and #. Use the arrows to scroll and F1–F5 for function keys. Hold F, A or P for an emergency key."),
            Model::Vista20p => ("VistaGuard Voice", "Enter your code, then 1 for Off, 2 for Away, 3 for Stay or 9 for Chime. Press # then * to hear status. Hold F, P or A for an emergency key."),
        };
        let bar = Rect::from_min_max(rect.left_bottom() - egui::vec2(0.0, 37.0), rect.right_bottom());
        let fill = theme::PANEL;
        let ink = theme::TEXT;
        ui.painter().rect_filled(bar, 0.0, fill);
        ui.painter().hline(bar.x_range(), bar.top(), Stroke::new(1.0, paint::mix(fill, ink, 0.19)));
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(12.0, 3.0))), |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new(label).font(theme::semi(12.0)).color(ink));
                if !view.hint.is_empty() {
                    let max = (ui.available_width() - 82.0).max(32.0);
                    ui.allocate_ui(egui::vec2(max, 24.0), |ui| {
                        ui.set_max_width(max);
                        ui.add(egui::Label::new(RichText::new(&view.hint).color(ink).size(12.0)).truncate())
                            .on_hover_text(&view.hint);
                    });
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button(RichText::new("Keys").size(12.0).color(ink), |ui| {
                        ui.set_max_width(290.0);
                        ui.label(theme::heading("Keyboard shortcuts"));
                        ui.label(keys);
                    });
                });
            });
        });
    }

    fn close_prompt(&mut self, ctx: &egui::Context, view: &View, layout_locked: bool) {
        if !self.close_dialog {
            return;
        }
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("close-dim")).fixed_pos(screen.min).order(egui::Order::Middle).show(ctx, |ui| {
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(160));
            ui.allocate_rect(screen, Sense::click());
        });
        let needs_code = self.cfg.close_needs_code || layout_locked;
        egui::Window::new("close-armed")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_width(440.0);
                let title = if view.status == StatusKind::Alarm { "RoomGuard is in alarm" } else { "RoomGuard is armed" };
                ui.label(RichText::new(title).font(theme::semi(19.0)));
                ui.add_space(4.0);
                if needs_code {
                    ui.label("Enter your code to close RoomGuard.");
                }
                ui.label("Monitoring stops when RoomGuard closes.");
                ui.add_space(8.0);
                let mut submit = false;
                if needs_code {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.close_code).password(true).hint_text("Your code").desired_width(150.0));
                    if self.close_focus {
                        r.request_focus();
                        self.close_focus = false;
                    }
                    submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if !self.close_error.is_empty() {
                        ui.label(RichText::new(&self.close_error).color(theme::AMBER));
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if views::accent_button(ui, "Close RoomGuard", theme::RED).clicked() {
                        submit = true;
                    }
                    if ui.button("Minimize instead").clicked() {
                        self.close_dialog = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    if ui.button("Keep it open").clicked() {
                        self.close_dialog = false;
                    }
                });
                if submit {
                    let ok = if needs_code { !self.close_code.is_empty() && self.verify_code() } else { true };
                    if ok {
                        self.close_dialog = false;
                        self.closing = true;
                        self.shutdown();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        self.close_code.clear();
                        self.close_error = "That code isn't right. Wrong codes count toward the keypad lockout.".to_string();
                        self.close_focus = true;
                    }
                }
            });
    }

    fn drive_shots(&mut self, ctx: &egui::Context, view: &View) {
        let act = {
            let Some(sh) = self.shots.as_mut() else {
                return;
            };
            ctx.request_repaint();
            let t = ctx.input(|i| i.time);
            let start = *sh.start.get_or_insert(t);
            let el = t - start;
            if let Some(name) = sh.awaiting {
                let img = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                if let Some(img) = img {
                    let mut rgba = Vec::with_capacity(img.pixels.len() * 4);
                    for px in &img.pixels {
                        rgba.extend_from_slice(&px.to_array());
                    }
                    let path = sh.dir.join(format!("{}.png", name));
                    match png::write(&path, img.size[0] as u32, img.size[1] as u32, &rgba) {
                        Ok(()) => util::log(&format!("saved {}", path.display())),
                        Err(e) => util::log(&format!("couldn't save {}: {}", path.display(), e)),
                    }
                    sh.awaiting = None;
                    sh.stage += 1;
                    sh.mark = el;
                } else if el - sh.mark > 15.0 {
                    util::log("a screenshot never arrived, skipping it");
                    sh.awaiting = None;
                    sh.stage += 1;
                    sh.mark = el;
                }
                ShotAct::Nothing
            } else {
                let since = el - sh.mark;
                let mut act = ShotAct::Nothing;
                let mut shoot = None;
                match sh.stage {
                    0 if el > 9.0 => shoot = Some("app-lcd"),
                    1 => {
                        act = ShotAct::Model(Model::Pc1550, 0);
                        sh.stage = 2;
                        sh.mark = el;
                    }
                    2 if since > 3.0 => shoot = Some("app-led"),
                    3 => {
                        act = ShotAct::Model(Model::Pc1832, 1);
                        sh.stage = 4;
                        sh.mark = el;
                    }
                    4 if el > 72.0 => shoot = Some("room-map"),
                    5 => {
                        act = ShotAct::Model(Model::Pc1832, 0);
                        sh.stage = 6;
                        sh.mark = el;
                    }
                    6 if since > 2.0 && view.status == StatusKind::Ready => {
                        act = ShotAct::Arm;
                        sh.stage = 7;
                        sh.mark = el;
                    }
                    7 if view.call.is_some() || since > 110.0 => {
                        sh.stage = 8;
                        sh.mark = el;
                    }
                    8 if since > 2.0 => shoot = Some("alarm"),
                    9 => {
                        act = ShotAct::Settings;
                        sh.stage = 10;
                        sh.mark = el;
                    }
                    10 if since > 1.5 => shoot = Some("settings"),
                    11 => act = ShotAct::Quit,
                    _ => {}
                }
                if let Some(name) = shoot {
                    sh.awaiting = Some(name);
                    sh.mark = el;
                    act = ShotAct::Shoot;
                }
                act
            }
        };
        match act {
            ShotAct::Nothing => {}
            ShotAct::Shoot => ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot),
            ShotAct::Model(m, tab) => {
                self.camera_view.tab = tab;
                if self.cfg.model != m {
                    self.cfg.model = m;
                    self.push_cfg();
                }
            }
            ShotAct::Arm => {
                for d in [1u8, 2, 3, 4] {
                    self.engine.send(EngineMsg::Key { key: Key::Digit(d), down: true });
                    self.engine.send(EngineMsg::Key { key: Key::Digit(d), down: false });
                }
            }
            ShotAct::Settings => {
                self.settings.open = true;
                self.settings.tab = 4;
            }
            ShotAct::Quit => {
                self.closing = true;
                self.shutdown();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

impl Drop for RoomGuardApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl eframe::App for RoomGuardApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Never let a UI bug crash the alarm panel: catch any panic, log it
        // (the global panic hook records file & line in roomguard.log), and
        // keep the window alive.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.update_inner(ctx, frame);
        }));
        if res.is_err() {
            util::log("the UI recovered from an internal error (the panic line above says where)");
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

impl RoomGuardApp {
    fn update_inner(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(export) = self.keypad_export.as_mut() {
            export.update(ctx, &self.engine, &self.audio);
            return;
        }
        let view = self.engine.view();
        let t = ctx.input(|i| i.time);
        if self.start_minimized {
            self.start_minimized = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            if !self.can_restart(&view) && self.shots.is_none() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.close_dialog = true;
                self.close_focus = true;
                self.close_error.clear();
            } else {
                self.closing = true;
                self.shutdown();
            }
        }
        if view.call.is_some() && !self.saw_call {
            self.saw_call = true;
            self.right_tab = 0;
            self.compact_dock = Some(Dock::Activity);
        } else if view.call.is_none() {
            self.saw_call = false;
        }
        let target = if self.cfg.ui.lights_on { 1.0 } else { 0.0 };
        if (self.lights - target).abs() > 0.002 {
            self.lights += (target - self.lights) * 0.18;
            ctx.request_repaint();
        } else {
            self.lights = target;
        }
        self.input.sync_doors(ctx, self.cfg.ui.door_open_1550, self.cfg.ui.door_open_5500, self.cfg.ui.door_open_6160);

        let mut changed = false;
        let layout_locked = view.armed && self.cfg.ui.lock_layout_while_armed && self.engine.lan.mode != crate::lan::Mode::Keypad;
        if layout_locked {
            self.settings.open = false;
        }
        self.top_bar(ctx, &view, layout_locked, &mut changed);
        self.trouble_banner(ctx, &view, &mut changed);
        self.face_entry_banner(ctx, &view);
        if let Some(notice) = &view.recovery_notice {
            egui::TopBottomPanel::top("state-recovery").show(ctx, |ui| {
                ui.label(RichText::new(notice).color(theme::AMBER));
            });
        }
        let keypad_only = layout_locked || self.cfg.ui.keypad_only;
        let wide = ctx.screen_rect().width() >= WIDE_LAYOUT;
        if wide || keypad_only {
            self.compact_dock = None;
        }
        if !keypad_only && self.cfg.ui.show_camera_sidebar && (wide || self.compact_dock == Some(Dock::Zones)) {
            if self.engine.lan.mode == crate::lan::Mode::Keypad {
                self.network_zones(ctx, &view, &mut changed);
            } else {
                self.left_panel(ctx, &view, &mut changed);
            }
        } else {
            self.camera_view.draw = views::camera::Draw::Off;
        }
        if !keypad_only && self.cfg.ui.show_monitoring_sidebar && self.engine.lan.mode != crate::lan::Mode::Keypad
            && (wide || self.compact_dock == Some(Dock::Activity)) {
            self.right_panel(ctx, &view);
        }
        egui::CentralPanel::default().frame(egui::Frame::none().fill(theme::BG)).show(ctx, |ui| {
            self.wall(ui, &view, t, keypad_only, &mut changed);
        });

        // Trigger a fresh empty-room calibration automatically once per app launch
        // as soon as setup is done, the real webcam is streaming, and the panel is disarmed.
        if !self.startup_calib_started
            && self.setup.is_none()
            && self.shots.is_none()
            && !view.armed
            && self.cfg.camera.enabled
            && (self.engine.lan.mode != crate::lan::Mode::Keypad || self.cfg.lan.share_camera)
            && self.cfg.camera.device != vision::DEMO_DEVICE
        {
            let ready_for_calib = self
                .cam
                .shared
                .lock()
                .map(|s| matches!(s.status, vision::CamStatus::Running) && s.preview.is_some() && !s.room_calibrated && s.calib.is_none())
                .unwrap_or(false);
            if ready_for_calib {
                self.startup_calib_started = true;
                self.cam.send(vision::CamCmd::CalibrateRoom);
            }
        }

        // Pressing Escape while drawing a zone cancels draw mode instead of pressing '#' on the keypad.
        if self.camera_view.draw != views::camera::Draw::Off && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.camera_view.draw = views::camera::Draw::Off;
        }

        let setup_visible = self.setup.is_some() && !layout_locked;
        let modal = setup_visible || self.settings.open || self.close_dialog || self.camera_view.draw != views::camera::Draw::Off;
        if layout_locked && !self.close_dialog {
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        self.input.supervise(ctx, &self.engine, view.model, modal);
        if !modal && self.input.keyboard(ctx, &self.engine, &self.audio, view.model) {
            // Auto-open the keypad cover when the user types on their physical keyboard.
            match view.model {
                Model::Pc1550 if !self.cfg.ui.door_open_1550 => {
                    self.cfg.ui.door_open_1550 = true;
                    changed = true;
                }
                Model::Pc1832 if !self.cfg.ui.door_open_5500 => {
                    self.cfg.ui.door_open_5500 = true;
                    changed = true;
                }
                Model::Vista20p if !self.cfg.ui.door_open_6160 => {
                    self.cfg.ui.door_open_6160 = true;
                    changed = true;
                }
                _ => {}
            }
        }
        self.settings.window(ctx, &mut self.cfg, &mut changed, &view, &self.engine, &self.cam, &self.audio, &self.updater);
        if self.settings.restart {
            self.settings.restart = false;
            self.want_restart = true;
        }
        if self.settings.rerun_setup {
            self.settings.rerun_setup = false;
            self.setup = Some(SetupView::new(&self.cfg));
        }
        if self.settings.wipe {
            self.settings.wipe = false;
            if self.can_restart(&self.engine.view()) {
                self.start_fresh(ctx);
                return;
            }
        }
        let mut setup_done = false;
        if let Some(setup) = self.setup.as_mut().filter(|_| !layout_locked) {
            setup_done = setup.ui(ctx, &mut self.cfg, &mut changed, &self.engine, &self.cam);
        }
        if setup_done {
            self.setup = None;
            if self.cfg.lan.mode != self.engine.lan.mode {
                self.want_restart = true;
            }
            if self.cfg.check_updates {
                self.updater.check(ctx);
            }
        }
        self.close_prompt(ctx, &view, layout_locked);
        if changed {
            self.push_cfg();
        }
        if self.save_at.map_or(false, |at| Instant::now() >= at) {
            self.save_at = None;
            if self.shots.is_none() && !self.wiped {
                self.cfg.save();
            }
        }
        if self.want_restart {
            self.want_restart = false;
            if self.can_restart(&self.engine.view()) {
                self.shutdown();
                update::relaunch();
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        self.drive_shots(ctx, &view);
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.cam.set_minimized(minimized);
        let ms = if minimized {
            1000
        } else if view.bell || view.status == StatusKind::Alarm || view.hold.is_some() {
            50
        } else {
            250
        };
        ctx.request_repaint_after(Duration::from_millis(ms));
    }
}
