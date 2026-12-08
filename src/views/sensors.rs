//! The zone list. Zones wired to the camera follow what it sees; any non-fire
//! zone can be drawn directly onto the Room Map or Live view with one click,
//! and unmapped zones stay available as virtual sensors you can open and close
//! by hand to test the panel.

use eframe::egui::{self, RichText};

use crate::config::CameraCfg;
use crate::engine::{EngineHandle, EngineMsg, View};
use crate::engine::types::ZoneKind;
use crate::theme;

use super::camera::{zone_color, zone_drawable};

/// Renders the Zones card. Returns `Some(zone_num)` when the user clicks
/// "Draw" to map a zone onto the camera/room map.
pub fn ui(ui: &mut egui::Ui, view: &View, cfg: &CameraCfg, engine: &EngineHandle) -> Option<u8> {
    ui.label(theme::heading("Zones"));
    ui.add_space(4.0);
    let mut want_draw: Option<u8> = None;
    let active_zones: Vec<_> = view.zones.iter().filter(|z| z.kind != ZoneKind::Null).collect();
    if active_zones.is_empty() {
        ui.add(egui::Label::new(theme::muted("No active zones. Enable zones in Settings -> Panel or Home Assistant.")).wrap());
        return None;
    }
    for z in active_zones {
        let (state, color) = if !z.note.is_empty() && (z.open || z.tamper || z.fault) {
            // The camera itself is the problem, so say that instead of "Open".
            (z.note.as_str(), theme::AMBER)
        } else if z.tamper {
            ("Tamper", theme::AMBER)
        } else if z.fault {
            ("Fault", theme::AMBER)
        } else if z.bypassed && !z.auto_bypass {
            ("Bypassed", theme::BLUE)
        } else if z.auto_bypass {
            ("Stay off", theme::MUTED)
        } else if z.open {
            ("Open", if view.armed { theme::RED } else { theme::AMBER })
        } else {
            ("Closed", theme::GREEN)
        };
        let home = view.home_zones[usize::from(z.num) - 1];
        let can_draw = !home && cfg.enabled && zone_drawable(z);
        let mapped_box = cfg.enabled && !home && cfg.zone_rect(z.num).is_some();
        let detail = if home {
            format!("{} · Home Assistant", z.kind.short())
        } else if mapped_box {
            format!("{} · Room map", z.kind.short())
        } else if z.camera {
            format!("{} · Camera", z.kind.short())
        } else {
            z.kind.short().to_string()
        };
        ui.separator();
        ui.horizontal(|ui| {
            let zone_color = if mapped_box { zone_color(z.num) } else { theme::MUTED };
            ui.label(RichText::new(format!("{:02}", z.num)).font(theme::semi(12.0)).color(zone_color));
            let row_width = ui.available_width();
            let status = if z.alarm { "Alarm" } else { state };
            let info = if status.chars().count() > 16 { "Trouble" } else { status };
            let chip_width = ui.painter().layout_no_wrap(info.to_owned(), theme::semi(11.5), color).size().x + 22.0;
            let name_width = (row_width - chip_width).max(40.0);
            ui.allocate_ui_with_layout(egui::vec2(name_width, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_max_width(name_width);
                ui.add(egui::Label::new(RichText::new(&z.label).font(theme::semi(13.5))).truncate())
                    .on_hover_text(&z.label);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                super::chip(ui, info, if z.alarm { theme::RED } else { color }).on_hover_text(state);
            });
        });
        ui.horizontal(|ui| {
            let can_simulate = !z.camera && !home;
            let actions_width = match (can_draw, can_simulate) {
                (true, true) => 113.0,
                (true, false) | (false, true) => 63.0,
                (false, false) => 4.0,
            };
            let detail_width = (ui.available_width() - actions_width).max(60.0);
            ui.allocate_ui_with_layout(egui::vec2(detail_width, 19.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_max_width(detail_width);
                ui.add(egui::Label::new(theme::muted(&detail)).truncate()).on_hover_text(&detail);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if can_simulate {
                    let open = view.sim.get(z.num as usize - 1).copied().unwrap_or(false);
                    if ui.small_button(if open { "Close" } else { "Open" }).on_hover_text("Simulate this sensor").clicked() {
                        engine.send(EngineMsg::SimZone { zone: z.num, open: !open });
                    }
                }
                if can_draw {
                    let label = if mapped_box { "Redraw" } else { "Draw" };
                    if ui.small_button(label).on_hover_text("Place this zone on the camera or Room Map").clicked() {
                        want_draw = Some(z.num);
                    }
                }
            });
        });
    }
    want_draw
}
