//! Cutting a picture: a frame over it, and a bar that saves the part as a copy.

use super::*;

const NEAR: f32 = 16.0;

/// The frame after a drag. `grab` is the sides that are held: left, top, right, bottom.
fn moved(part: Rect, grab: [bool; 4], by: Vec2, least: Vec2) -> Rect {
    if grab == [true; 4] {
        let by = vec2(by.x.clamp(-part.left(), 1.0 - part.right()), by.y.clamp(-part.top(), 1.0 - part.bottom()));
        return part.translate(by);
    }
    let least = least.min(Vec2::splat(1.0));
    let mut r = part;
    if grab[0] {
        r.min.x = (r.min.x + by.x).min(r.max.x - least.x).max(0.0);
    }
    if grab[1] {
        r.min.y = (r.min.y + by.y).min(r.max.y - least.y).max(0.0);
    }
    if grab[2] {
        r.max.x = (r.max.x + by.x).max(r.min.x + least.x).min(1.0);
    }
    if grab[3] {
        r.max.y = (r.max.y + by.y).max(r.min.y + least.y).min(1.0);
    }
    r
}

impl Viewer {
    pub(super) fn can_crop(&self) -> bool {
        let still = matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Picture(p)) if !p.ink && p.frames.len() == 1);
        still && self.back.is_empty() && !matches!(doc::extension(&self.path).as_str(), "svg" | "svgz")
    }

    /// The frame over the picture, which is at `place`.
    pub(super) fn crop_frame(&mut self, ui: &Ui, response: &egui::Response, place: Rect) {
        let Some(part) = self.view.crop else { return };
        let on = |r: Rect| Rect::from_min_max(place.min + r.min.to_vec2() * place.size(), place.min + r.max.to_vec2() * place.size());
        let frame = on(part);
        let held = |at: Pos2| -> Option<[bool; 4]> {
            if !frame.expand(NEAR).contains(at) {
                return None;
            }
            let near = |a: f32, b: f32| (a - b).abs() < NEAR;
            let g = [near(at.x, frame.left()), near(at.y, frame.top()), near(at.x, frame.right()), near(at.y, frame.bottom())];
            Some(if g == [false; 4] { [true; 4] } else { [g[0], g[1], g[2] && !g[0], g[3] && !g[1]] })
        };
        if let Some(g) = response.hover_pos().and_then(held).or(self.view.grab) {
            use egui::CursorIcon as C;
            ui.ctx().set_cursor_icon(match g {
                [true, true, true, true] => C::Move,
                [true, true, ..] | [_, _, true, true] => C::ResizeNwSe,
                [true, _, _, true] | [_, true, true, _] => C::ResizeNeSw,
                [true, ..] | [_, _, true, _] => C::ResizeHorizontal,
                _ => C::ResizeVertical,
            });
        }
        if response.drag_started() {
            self.view.grab = ui.input(|i| i.pointer.press_origin()).and_then(held);
        }
        if let Some(grab) = self.view.grab.filter(|_| response.dragged()) {
            let size = place.size().max(vec2(1.0, 1.0));
            self.view.crop = Some(moved(part, grab, response.drag_delta() / size, vec2(24.0, 24.0) / size));
        }
        if response.drag_stopped() {
            self.view.grab = None;
        }
        let painter = ui.painter_at(response.rect);
        let dark = Color32::from_black_alpha(150);
        for r in [
            Rect::from_min_max(place.min, pos2(place.right(), frame.top())),
            Rect::from_min_max(pos2(place.left(), frame.bottom()), place.max),
            Rect::from_min_max(pos2(place.left(), frame.top()), frame.left_bottom()),
            Rect::from_min_max(frame.right_top(), pos2(place.right(), frame.bottom())),
        ] {
            painter.rect_filled(r, 0.0, dark);
        }
        for third in [1.0 / 3.0, 2.0 / 3.0] {
            let thin = Stroke::new(1.0_f32, Color32::from_white_alpha(70));
            painter.vline(frame.left() + frame.width() * third, frame.y_range(), thin);
            painter.hline(frame.x_range(), frame.top() + frame.height() * third, thin);
        }
        painter.rect_stroke(frame, 0.0, Stroke::new(1.5_f32, Color32::WHITE), egui::StrokeKind::Middle);
        for corner in [frame.left_top(), frame.right_top(), frame.left_bottom(), frame.right_bottom()] {
            painter.circle(corner, 5.0, Color32::WHITE, Stroke::new(1.0_f32, Color32::from_black_alpha(120)));
        }
    }

    pub(super) fn crop_bar(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let Some(part) = self.view.crop else { return };
        let size = self.loaded.as_ref().and_then(|l| l.facts.iter().find(|f| f.0 == "Size")).and_then(|f| {
            let (w, h) = f.1.split_once(" × ")?;
            let (w, h): (f32, f32) = (w.parse().ok()?, h.parse().ok()?);
            Some(if self.view.turns % 2 == 1 { vec2(h, w) } else { vec2(w, h) })
        });
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin::symmetric(14, 8));
        egui::TopBottomPanel::bottom("crop").frame(frame).show_separator_line(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let words = size.map_or(String::new(), |s| format!("{:.0} × {:.0}", s.x * part.width(), s.y * part.height()));
                ui.label(RichText::new(format!("Drag the corners to crop    {words}")).color(self.theme.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = egui::Button::new(RichText::new("Save a copy").color(self.theme.on_accent)).fill(self.theme.accent);
                    if ui.add(save).on_hover_text("The first picture stays as it is  (Enter)").clicked() {
                        acts.push(Act::SaveCopy);
                    }
                    if ui.button("Cancel").clicked() {
                        self.view.crop = None;
                    }
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_stays_on_the_picture() {
        let part = Rect::from_min_max(pos2(0.2, 0.2), pos2(0.8, 0.8));
        let least = vec2(0.1, 0.1);
        let r = moved(part, [true; 4], vec2(5.0, -5.0), least);
        assert!((r.max.x - 1.0).abs() < 1e-5 && r.min.y.abs() < 1e-5 && (r.width() - 0.6).abs() < 1e-5);
        let r = moved(part, [true, false, false, true], vec2(9.0, 9.0), least);
        assert!((r.min.x - 0.7).abs() < 1e-5 && r.max.y == 1.0 && r.max.x == 0.8);
        let small = moved(part, [false, false, true, false], vec2(-9.0, 0.0), least);
        assert!((small.width() - 0.1).abs() < 1e-5);
        // a frame as large as the picture, on a picture smaller than the least frame
        moved(Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), [true, true, false, false], vec2(0.5, 0.5), vec2(3.0, 3.0));
    }
}
