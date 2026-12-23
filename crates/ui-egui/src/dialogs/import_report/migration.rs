//! Review what made it into the document before choosing a new native filename.
use super::{FigApp, Report, RichText, Tokens, Value, tr, trn};
use crate::widgets::button;

pub(super) fn show(app: &mut FigApp, ctx: &egui::Context) {
    let Some(report) = app.ui.import_report.as_mut() else { return };
    let Some(data) = report.migration.as_ref() else { return };
    let current = app.session.ds().is_ok_and(|d| d.uid == report.uid);
    let mut open = true;
    let mut close = false;
    let mut save = false;
    let mut focused = false;
    let t = Tokens::get(ctx);
    let bounds = ctx.content_rect();
    crate::dialogs::window(tr("Import summary"), ctx).open(&mut open).show(ctx, |ui| {
        ui.set_width((bounds.width() - 52.).clamp(140., 468.));
        ui.add(egui::Label::new(RichText::new(&report.name).strong().size(16.)).truncate());
        ui.label(RichText::new(tr("Editable copy · The original file stays unchanged.")).color(t.text_secondary));
        ui.add_space(8.);
        egui::ScrollArea::vertical().id_salt(("design_copy", report.uid)).max_height((bounds.height() - 225.).clamp(95., 440.)).show(ui, |ui| {
            inventory(ui, report, data);
            ui.add_space(8.);
            ui.separator();
            ui.add_space(4.);
            let missing = data["missingFontCount"].as_u64().unwrap_or_default();
            if missing > 0 {
                ui.label(RichText::new(format!("{} ({missing})", tr("Missing fonts"))).strong());
                let names = data["missingFonts"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
                ui.label(names.join(", "));
                ui.add_space(6.);
            }
            if report.notes.is_empty() {
                ui.label(tr("No compatibility warnings reported"));
            } else {
                ui.label(RichText::new(format!("{} ({})", tr("Compatibility notes"), report.note_count)).strong());
                for note in &report.shown {
                    ui.add_space(3.);
                    ui.label(note);
                }
                let omitted = report.note_count.saturating_sub(report.notes.len());
                if omitted > 0 {
                    ui.label(trn("{n} more notes omitted from this report", omitted, &[]));
                }
            }
        });
        ui.add_space(12.);
        ui.horizontal_wrapped(|ui| {
            let done = button(ui, tr("Close"), false, true);
            if report.focus_pending && ui.is_visible() {
                focused = true;
                done.request_focus();
                crate::a11y::named_button(&done, tr("Close"));
            }
            close = done.clicked();
            let copy = button(ui, tr("Copy report"), false, true);
            if copy.clicked() {
                ctx.copy_text(format!("{:#}", report.inspect()));
            }
            let native = button(ui, tr("Save .figcraft…"), true, current);
            save = native.clicked();
            for action in [done, copy, native] {
                if action.has_focus() {
                    ui.painter().rect_stroke(
                        action.rect.expand(2.),
                        egui::CornerRadius::same(5),
                        egui::Stroke::new(2., t.accent_text),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        });
    });
    report.focus_pending &= !focused;
    if close || !open || save {
        app.ui.import_report = None;
    }
    if save {
        app.save_copy_dialog(true);
    }
}

fn inventory(ui: &mut egui::Ui, r: &Report, m: &Value) {
    let count = |key: &str| m[key].as_u64().unwrap_or_default();
    let stats = [
        (tr("Pages"), r.pages.unwrap_or_default()),
        (tr("Layers"), r.layers.unwrap_or_default()),
        (tr("Frames"), count("frames")),
        (tr("Text layers"), count("text")),
        (tr("Images"), r.images.unwrap_or_default()),
        (tr("Auto layout"), count("autoLayout")),
        (tr("Components"), count("components")),
        (tr("Instances"), count("instances")),
        (tr("Component sets"), count("componentSets")),
        (tr("Interactions"), count("interactions")),
        (tr("Styles"), count("styles")),
        (tr("Variables"), count("variables")),
        (tr("Collections"), count("collections")),
        (tr("Variable bindings"), count("bindings")),
    ];
    let columns = if ui.available_width() > 375. { 2 } else { 1 };
    egui::Grid::new("design_copy_inventory").spacing([14., 5.]).show(ui, |ui| {
        for row in stats.chunks(columns) {
            for &(label, value) in row {
                ui.strong(value.to_string());
                ui.label(label);
            }
            ui.end_row();
        }
    });
    if count("libraryLayers") > 0 {
        ui.label(format!("{} · {}", tr("Library layers included in total"), count("libraryLayers")));
    }
    if m["supplementalVariables"] == true {
        ui.label(tr("Included local variables JSON"));
    }
    ui.add_space(6.);
    ui.collapsing(tr("Layers by page"), |ui| {
        let pages = m["pages"].as_array().map_or(&[][..], Vec::as_slice);
        for page in pages {
            ui.label(format!("{} · {}", page["name"].as_str().unwrap_or_default(), page["layers"]));
        }
        if r.pages.unwrap_or_default() > pages.len() as u64 {
            ui.label(tr("Showing the first 100 pages."));
        }
    });
}
