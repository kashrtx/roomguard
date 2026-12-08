//! Exports the desktop painter's panel faces and touch geometry for Android.
use std::path::PathBuf;

use eframe::egui::{self, Color32, Rect};
use serde::Serialize;

use super::{classic, lcd, vista, KeyInput, Xf};
use crate::audio::AudioHandle;
use crate::engine::{types::{Led, Model}, EngineHandle, View};

const MODELS: [Model; 3] = [Model::Pc1550, Model::Pc1832, Model::Vista20p];

#[derive(Default, Serialize)]
pub(super) struct Geometry {
    bounds: [f32; 4],
    face: [f32; 4],
    scale: f32,
    lcd: Option<[f32; 4]>,
    lights: Vec<[f32; 2]>,
    light_halos: Vec<Option<(f32, [u8; 3])>>,
    pub(super) keys: Vec<(u32, [f32; 4])>,
    controls: Option<[f32; 4]>,
    #[serde(skip)]
    pub(super) face_only: bool,
}

pub(super) fn rect_box(rect: Rect) -> [f32; 4] {
    [rect.left(), rect.top(), rect.right(), rect.bottom()]
}

impl Geometry {
    pub(super) fn panel(&mut self, bounds: Rect, face: Rect, xf: Xf) {
        let margin = xf.s(18.0);
        self.bounds = rect_box(bounds.expand(margin));
        self.face = rect_box(face.expand(margin));
        self.scale = xf.scale;
    }
    pub(super) fn lcd(&mut self, rect: Rect) { self.lcd = Some(rect_box(rect)); }
    pub(super) fn controls(&mut self, rect: Rect) { self.controls = Some(rect_box(rect)); }
    pub(super) fn light(&mut self, p: egui::Pos2, halo: Option<(f32, Color32)>) {
        self.lights.push([p.x, p.y]);
        self.light_halos.push(halo.map(|(radius, color)| (radius, [color.r(), color.g(), color.b()])));
    }
}

pub(crate) struct Export {
    dir: PathBuf,
    stage: usize,
    drawn: usize,
    awaiting: bool,
    input: KeyInput,
    wall: bool,
    face_only: bool,
    lights: f32,
}

impl Export {
    pub(crate) fn new(dir: PathBuf) -> Self {
        std::fs::create_dir_all(&dir).expect("create keypad export directory");
        let theme = std::env::var("ROOMGUARD_KEYPAD_EXPORT").unwrap_or_default();
        let wall = matches!(theme.as_str(), "wall-day" | "wall-night");
        let lights = if theme == "wall-night" { 0.28 } else { 1.0 };
        let face_only = wall || theme == "compact-day";
        Self { dir, stage: 0, drawn: 0, awaiting: false, input: KeyInput::default(), wall, face_only, lights }
    }

    pub(crate) fn update(&mut self, ctx: &egui::Context, engine: &EngineHandle, audio: &AudioHandle) {
        if let Some(image) = ctx.input(|input| input.events.iter().find_map(|event| match event {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })) {
            if self.awaiting {
                let name = format!("panel-{:02}", self.stage);
                let rgba: Vec<u8> = image.pixels.iter().flat_map(|px| px.to_array()).collect();
                crate::png::write(&self.dir.join(format!("{name}.png")), image.size[0] as u32, image.size[1] as u32, &rgba)
                    .expect("write desktop keypad rendering");
                let geometry = self.input.geometry.as_ref().expect("keypad geometry");
                std::fs::write(self.dir.join(format!("{name}.json")), serde_json::to_vec(geometry).unwrap())
                    .expect("write desktop keypad geometry");
                self.stage += 1;
                self.drawn = 0;
                self.awaiting = false;
            }
        }
        if self.stage >= 12 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let model = MODELS[self.stage / 4];
        let open = if self.stage % 4 < 2 { 1.0 } else { 0.0 };
        let lit = if self.stage % 2 == 1 { Led::On } else { Led::Off };
        let view = View { model, backlight: 1.0, contrast: 0.8, leds: [lit; 11],
            lcd_leds: [lit; 4], ..View::default() };
        self.input.door_anim_1550 = open;
        self.input.door_anim_5500 = open;
        self.input.door_anim_6160 = open;
        self.input.geometry = Some(Geometry { face_only: self.face_only && open == 1.0, ..Geometry::default() });
        let background = if self.wall { Color32::BLACK } else { Color32::from_rgb(210, 204, 192) };
        egui::CentralPanel::default().frame(egui::Frame::none().fill(background)).show(ctx, |ui| {
            let area = ui.max_rect().shrink(66.0);
            match model {
                Model::Pc1550 => classic::draw(ui, area, &view, &mut self.input, engine, audio, self.lights, 0.0),
                Model::Pc1832 => lcd::draw(ui, area, &view, &mut self.input, engine, audio, self.lights, 0.0),
                Model::Vista20p => vista::draw(ui, area, &view, &mut self.input, engine, audio, self.lights, 0.0),
            };
        });
        self.drawn += 1;
        if self.drawn >= 3 && !self.awaiting {
            self.awaiting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        ctx.request_repaint();
    }
}
