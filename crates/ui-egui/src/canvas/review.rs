use super::{FigApp, NodeId, Ui, linked_page};

/// Render an isolated camera on the actual linked page. Never select a page,
/// record a view in the file or move another participant's camera for a preview.
pub(crate) fn review_page(app: &mut FigApp, ui: &mut Ui, page: NodeId, center: egui::Pos2, zoom: f32) {
    let Ok(ds) = app.session.ds_mut() else { return };
    let old = (ds.page, ds.view.clone(), ds.fit_when_sized, ds.focus.take(), std::mem::take(&mut ds.selection));
    ds.page = page;
    ds.fit_when_sized = false;
    ds.view.cx = f64::from(center.x);
    ds.view.cy = f64::from(center.y);
    ds.view.vw = f64::from(ui.max_rect().width());
    ds.view.vh = f64::from(ui.max_rect().height());
    ds.view.zoom = f64::from(zoom);
    ds.view.bottom_inset = 0.;
    let viewport = (app.canvas.rect, app.canvas.window, app.canvas.shown.take());
    linked_page(app, ui);
    (app.canvas.rect, app.canvas.window, app.canvas.shown) = viewport;
    if let Ok(ds) = app.session.ds_mut() {
        (ds.page, ds.view, ds.fit_when_sized, ds.focus, ds.selection) = old;
    }
}
