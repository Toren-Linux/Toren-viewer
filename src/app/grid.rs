//! A folder as small pictures.

use super::*;
use crate::archive::Entry;
use crate::thumbs::{self, Thumbs};

const GAP: f32 = 10.0;
const NAME: f32 = 26.0;

impl Viewer {
    /// From a file to its folder as a grid, and in a folder between grid and list.
    pub(super) fn show_grid(&mut self, ctx: &egui::Context) {
        if self.path.is_dir() {
            self.grid = !self.grid;
            return;
        }
        if let Some(folder) = self.path.parent().map(Path::to_path_buf).filter(|_| self.back.is_empty()) {
            self.grid = true;
            self.grid_from = Some(self.path.clone());
            self.open(ctx, folder);
        }
    }

    pub(super) fn photo_grid(&mut self, ui: &mut Ui, entries: &[Entry], acts: &mut Vec<Act>) {
        if entries.is_empty() {
            ui.centered_and_justified(|ui| ui.label(RichText::new("This folder is empty").color(self.theme.dim)));
            return;
        }
        let ctx = ui.ctx().clone();
        let thumbs = self.thumbs.get_or_insert_with(|| Thumbs::new(&ctx));
        for (path, image) in thumbs.ready.try_iter() {
            let texture = image.map(|i| ctx.load_texture("thumb", i, TextureOptions::LINEAR));
            self.small.insert(path, texture);
        }
        let room = ui.available_width() - 2.0 * GAP - 8.0;
        let want = (176.0 * self.text_size / 14.0).clamp(90.0, room.max(90.0));
        let columns = ((room + GAP) / (want + GAP)).floor().max(1.0);
        let side = (room - GAP * (columns - 1.0)) / columns;
        let columns = columns as usize;
        let row = side * 0.8 + NAME + GAP;
        let from = self.grid_from.take().and_then(|f| entries.iter().position(|e| Some(OsStr::new(&e.name)) == f.file_name()));
        if from.is_some() {
            self.view.cell = from.map(|i| (i, 0));
        }
        let mut area = ScrollArea::vertical().id_salt("grid").auto_shrink(false);
        let go = self.view.go.take().or(from);
        if let Some(go) = go {
            area = area.vertical_scroll_offset(((go / columns) as f32 * row - ui.available_height() / 3.0).max(0.0));
        }
        let mut wanted = Vec::new();
        let mut shown = HashSet::new();
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, row, entries.len().div_ceil(columns), |ui, rows| {
            scroll_keys(ui);
            for r in rows {
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::hover());
                for c in 0..columns {
                    let i = r * columns + c;
                    let Some(e) = entries.get(i) else { break };
                    let min = pos2(line.left() + GAP + 4.0 + c as f32 * (side + GAP), line.top() + GAP);
                    let cell = Rect::from_min_size(min, vec2(side, row - GAP));
                    let path = self.path.join(&e.name);
                    let response = ui.interact(cell, ui.id().with(("cell", i)), Sense::click());
                    let last = self.view.cell == Some((i, 0));
                    let found = self.view.hits.binary_search(&i).is_ok();
                    if response.hovered() || last || found {
                        let fill = if response.hovered() { self.theme.hover } else { self.theme.accent.gamma_multiply(0.18) };
                        ui.painter().rect_filled(cell, self.round(), fill);
                    }
                    let frame = Rect::from_min_max(cell.min, pos2(cell.right(), cell.bottom() - NAME)).shrink(6.0);
                    match self.small.get(&path) {
                        Some(Some(t)) => {
                            let own = t.size_vec2();
                            let fit = own * (frame.width() / own.x).min(frame.height() / own.y).min(1.0);
                            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                            ui.painter().image(t.id(), Rect::from_center_size(frame.center(), fit), whole, Color32::WHITE);
                        }
                        made => {
                            if made.is_none() && !e.folder && thumbs::handles(&path) {
                                wanted.push(path.clone());
                            }
                            if self.icons {
                                let (icon, ink) = if e.folder { (ico::FOLDER, self.theme.accent) } else { (icon_for(&path), self.theme.dim) };
                                let size = (side * 0.28).min(56.0);
                                ui.painter().text(frame.center(), Align2::CENTER_CENTER, icon, theme::icon(size), ink);
                            }
                        }
                    }
                    let font = FontId::proportional(12.5);
                    let under = Rect::from_min_max(pos2(cell.left() + 6.0, cell.bottom() - NAME), cell.right_bottom() - vec2(6.0, 4.0));
                    let wide = ui.fonts(|f| f.layout_no_wrap(e.name.clone(), font.clone(), self.theme.ink)).size().x;
                    let left = under.center().x - wide.min(under.width()) / 2.0;
                    clipped(ui, Rect::from_min_max(pos2(left, under.top()), under.max), &e.name, font, self.theme.ink);
                    if response.on_hover_text(&e.name).clicked() {
                        acts.push(Act::Open(path.clone()));
                    }
                    shown.insert(path);
                }
            }
        });
        // far ones give their memory back
        if self.small.len() > 600 {
            self.small.retain(|p, _| shown.contains(p));
        }
        if let Some(t) = &self.thumbs {
            t.want(wanted);
        }
    }
}
