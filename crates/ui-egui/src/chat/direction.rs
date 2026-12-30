//! Optional templates and delivery targets for Studio Pro.
use egui::{TextureHandle, Ui, vec2};
use figcraft_agent::config::{StudioOptions, StudioOutput};

use crate::{a11y, i18n::tr};

const CATEGORIES: [(&str, &str); 8] = [
    ("", "Auto"),
    ("analytics", "Analytics"),
    ("members", "Members"),
    ("profile", "Profile"),
    ("learning", "Learning"),
    ("hospitality", "Hospitality"),
    ("commerce", "Commerce"),
    ("general", "General"),
];

const DIRECTIONS: [(&str, &str); 4] = [("", "Auto"), ("editorial", "Editorial"), ("studio", "Studio"), ("bold", "Bold")];

fn selection_label(choices: &[(&str, &str)], value: &str) -> String {
    choices.iter().find(|(id, _)| *id == value).map_or_else(|| tr("Auto"), |(_, label)| tr(label)).to_owned()
}

/// Keep the default path conversational. A specific template is a deliberate
/// user constraint. Browsing the categories never changes the current brief.
pub(super) fn controls(ui: &mut Ui, options: &mut StudioOptions) {
    let label = match options.output {
        StudioOutput::Both => "Canvas + web prototype",
        StudioOutput::Native => "Canvas",
        StudioOutput::React => "Web prototype",
    };
    let output = format!("{} · {}", tr("Output"), tr(label));
    let menu = ui.menu_button(&output, |ui| {
        for (target, name) in
            [(StudioOutput::Both, "Canvas + web prototype"), (StudioOutput::Native, "Canvas"), (StudioOutput::React, "Web prototype")]
        {
            let response = ui.selectable_value(&mut options.output, target, tr(name));
            a11y::menu_item(&response, tr(name), "", Some(options.output == target));
            if response.clicked() {
                ui.close();
            }
        }
    });
    a11y::menu_button(&menu.response, &output, a11y::menu_open(&menu.response));
    let caption = options.template.split_once('/').map_or_else(
        || tr("Template").to_owned(),
        |(cat, style)| format!("{} · {}", selection_label(&CATEGORIES, cat), selection_label(&DIRECTIONS, style)),
    );
    let menu = ui.menu_button(&caption, |ui| {
        if ui.selectable_value(&mut options.template, String::new(), tr("Let the agent decide")).clicked() {
            ui.close();
        }
        ui.separator();
        for (cat, name) in CATEGORIES.into_iter().skip(1) {
            ui.menu_button(tr(name), |ui| {
                for (id, title) in DIRECTIONS.into_iter().skip(1) {
                    let value = format!("{cat}/{id}");
                    ui.horizontal(|ui| {
                        if let Some(texture) = preview(ui, cat, id) {
                            let image = egui::Image::new(&texture).max_size(vec2(144.0, 100.0));
                            let button = ui.add(egui::Button::image(image).selected(options.template == value));
                            a11y::label(&button, tr(title));
                            if button.clicked() {
                                options.template = value.clone();
                                ui.close();
                            }
                        }
                        if ui.selectable_value(&mut options.template, value, tr(title)).clicked() {
                            ui.close();
                        }
                    });
                }
            });
        }
    });
    a11y::menu_button(&menu.response, &caption, a11y::menu_open(&menu.response));
}

/// Read the app-bundled previews lazily, retaining each texture while its menu is visible.
fn preview(ui: &Ui, category: &str, direction: &str) -> Option<TextureHandle> {
    let key = egui::Id::unique(("studio-direction-preview", category, direction));
    if let Some(texture) = ui.ctx().data(|data| data.get_temp::<TextureHandle>(key)) {
        return Some(texture);
    }
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    let base = if contents.file_name().is_some_and(|name| name == "Contents") {
        contents.join("Resources/preview/studio16/designs")
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/figcraft/preview/studio16/designs")
    };
    let pixels = image::open(base.join(category).join(format!("{direction}.png"))).ok()?.thumbnail(440, 304).to_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_raw());
    let texture = ui.ctx().load_texture(format!("studio-preview-{category}-{direction}"), image, egui::TextureOptions::LINEAR);
    ui.ctx().data_mut(|data| data.insert_temp(key, texture.clone()));
    Some(texture)
}
