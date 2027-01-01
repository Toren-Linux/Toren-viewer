//! Marking a PDF: a bar with the tools, and the marks over the pages until a
//! copy is saved.

use super::*;
use crate::marks::{self, Mark, What};
use crate::pages::Pages;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tool {
    Highlight,
    Pen,
    Note,
    Sign,
}

/// What is being marked, and with what.
pub(super) struct Marking {
    tool: Tool,
    colour: usize,
    /// The line under the pen.
    line: Option<(usize, Vec<Pos2>)>,
    /// The note being written.
    note: Option<(usize, Pos2, String)>,
    focus: bool,
    signature: Option<Vec<Vec<Pos2>>>,
}

/// For the highlighter, and darker ones for the pen and the notes.
const LIGHT: [[u8; 3]; 4] = [[255, 235, 90], [170, 240, 150], [150, 215, 255], [255, 180, 205]];
const DARK: [[u8; 3]; 4] = [[20, 20, 20], [200, 30, 40], [20, 70, 190], [20, 130, 70]];
const PEN: f32 = 1.8;
/// A signature as it is first put down, in points.
const SIGNED: f32 = 150.0;

fn paint(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

impl Viewer {
    pub(super) fn can_mark(&self) -> bool {
        self.own_file() && matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Pages(p)) if !p.spaces.is_empty())
    }

    pub(super) fn mark_tools(&mut self) {
        if self.view.marking.is_some() {
            if !self.view.marks.is_empty() {
                return self.say("Save a copy first, or undo the marks");
            }
            self.view.marking = None;
            return;
        }
        let signature = marks::signature();
        self.view.marking = Some(Marking { tool: Tool::Highlight, colour: 0, line: None, note: None, focus: false, signature });
    }

    pub(super) fn highlighting(&self) -> bool {
        self.view.marking.as_ref().is_some_and(|m| m.tool == Tool::Highlight)
    }

    /// The chosen words become a highlight when the pointer lets go.
    pub(super) fn highlight_picked(&mut self) {
        let Some([a, b]) = self.view.pick.filter(|[a, b]| a != b) else { return };
        let Some(m) = &self.view.marking else { return };
        let colour = LIGHT[m.colour];
        for page in a.0.min(b.0)..=a.0.max(b.0) {
            let lines = self.picked(page).map(pages::lines).unwrap_or_default();
            if !lines.is_empty() {
                self.view.marks.push(Mark { page, colour, what: What::Highlight(lines) });
            }
        }
        self.view.pick = None;
    }

    /// The pen, notes and signatures. `places` are the pages on screen.
    pub(super) fn mark_pages(&mut self, ui: &Ui, response: &egui::Response, places: &[(usize, Rect)], zoom: f32) {
        let Some(m) = &mut self.view.marking else { return };
        let on = |at: Pos2| places.iter().find(|p| p.1.contains(at)).map(|(i, r)| (*i, ((at - r.min) / zoom).to_pos2()));
        if m.tool != Tool::Highlight && response.hover_pos().and_then(on).is_some() {
            ui.ctx().set_cursor_icon(if m.tool == Tool::Note { egui::CursorIcon::Text } else { egui::CursorIcon::Crosshair });
        }
        match m.tool {
            Tool::Highlight => {}
            Tool::Pen => {
                let down = response.is_pointer_button_down_on();
                if let Some(at) = response.interact_pointer_pos().filter(|_| down) {
                    match &mut m.line {
                        None => {
                            let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
                            m.line = on(from).map(|(page, p)| (page, vec![p]));
                        }
                        Some((page, line)) => {
                            // a line stays on the page it began on
                            if let Some((i, r)) = places.iter().find(|p| p.0 == *page) {
                                debug_assert_eq!(i, page);
                                let p = ((at.clamp(r.min, r.max) - r.min) / zoom).to_pos2();
                                if line.last().is_none_or(|l| l.distance(p) * zoom > 1.0) {
                                    line.push(p);
                                }
                            }
                        }
                    }
                } else if let Some((page, line)) = m.line.take() {
                    self.view.marks.push(Mark { page, colour: DARK[m.colour], what: What::Pen(vec![line], PEN) });
                }
            }
            Tool::Note => {
                if response.clicked()
                    && let Some((page, at)) = response.interact_pointer_pos().and_then(on)
                {
                    self.end_note();
                    if let Some(m) = &mut self.view.marking {
                        m.note = Some((page, at, String::new()));
                        m.focus = true;
                    }
                }
            }
            Tool::Sign => {
                if response.clicked()
                    && let Some((page, at)) = response.interact_pointer_pos().and_then(on)
                    && let Some(lines) = &m.signature
                {
                    let high = lines.iter().flatten().map(|p| p.y).fold(0.0, f32::max);
                    let from = at - vec2(SIGNED / 2.0, high * SIGNED / 2.0);
                    let lines = lines.iter().map(|l| l.iter().map(|p| from + p.to_vec2() * SIGNED).collect()).collect();
                    self.view.marks.push(Mark { page, colour: DARK[m.colour], what: What::Pen(lines, PEN * 0.8) });
                }
            }
        }
    }

    /// The written note joins the marks.
    pub(super) fn end_note(&mut self) {
        let Some(m) = &mut self.view.marking else { return };
        let Some((page, at, words)) = m.note.take() else { return };
        let words = words.trim_end().to_string();
        if words.trim().is_empty() {
            return;
        }
        if !marks::writable(&words) {
            m.note = Some((page, at, words));
            return self.say("A note can hold only Latin letters");
        }
        let colour = DARK[m.colour];
        self.view.marks.push(Mark { page, colour, what: What::Note(at, words) });
    }

    pub(super) fn show_marks(&mut self, ui: &mut Ui, page: usize, place: Rect, zoom: f32) {
        let at = |p: Pos2| place.min + p.to_vec2() * zoom;
        let stroke = |ui: &Ui, line: &[Pos2], width: f32, c: Color32| {
            let points: Vec<Pos2> = line.iter().map(|p| at(*p)).collect();
            if let [only] = points[..] {
                ui.painter().circle_filled(only, width * zoom / 2.0, c);
            }
            ui.painter().add(egui::Shape::line(points, Stroke::new(width * zoom, c)));
        };
        for mark in self.view.marks.iter().filter(|m| m.page == page) {
            let c = paint(mark.colour);
            match &mark.what {
                What::Highlight(rects) => {
                    for r in rects {
                        ui.painter().rect_filled(Rect::from_min_max(at(r.min), at(r.max)), 0.0, c.gamma_multiply(0.45));
                    }
                }
                What::Pen(lines, width) => lines.iter().for_each(|l| stroke(ui, l, *width, c)),
                What::Note(p, words) => {
                    let font = FontId::proportional(marks::LETTERS * zoom);
                    ui.painter().text(at(*p + vec2(2.0, 0.0)), Align2::LEFT_TOP, words, font, c);
                }
            }
        }
        let mut done = false;
        if let Some(m) = &mut self.view.marking {
            let c = paint(DARK[m.colour]);
            if let Some((_, line)) = m.line.as_ref().filter(|l| l.0 == page) {
                stroke(ui, line, PEN, c);
            }
            if let Some((_, p, words)) = m.note.as_mut().filter(|n| n.0 == page) {
                let size = (marks::note_size(words) * zoom).max(vec2(160.0, 0.0)) + vec2(20.0, 8.0);
                let edit = egui::TextEdit::multiline(words).desired_rows(1).font(FontId::proportional(marks::LETTERS * zoom)).text_color(c);
                let edit = edit.background_color(Color32::from_rgb(255, 253, 235)).hint_text("Write here");
                let edit = ui.put(Rect::from_min_size(at(*p), size), edit.desired_width(size.x));
                if std::mem::take(&mut m.focus) {
                    edit.request_focus();
                }
                done = edit.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
            }
        }
        if done {
            self.end_note();
        }
    }

    pub(super) fn undo_mark(&mut self) {
        if self.view.marks.pop().is_none() && self.view.marking.is_some() {
            self.say("Nothing to undo");
        }
    }

    pub(super) fn save_marks(&mut self, ctx: &egui::Context) {
        self.end_note();
        if self.view.marks.is_empty() {
            return self.say("There are no marks yet");
        }
        let Some(Doc::Pages(Pages { spaces, .. })) = self.loaded.as_ref().map(|l| &l.doc) else { return };
        let (path, all, spaces) = (self.path.clone(), self.view.marks.clone(), spaces.clone());
        self.work(ctx, "Saving…", move || marks::save(&path, &all, &spaces).map(News::Saved));
    }

    pub(super) fn signed(&mut self) {
        if let Some(m) = &mut self.view.marking {
            m.signature = marks::signature();
            m.tool = Tool::Sign;
        }
        self.say("Click where the signature goes");
    }

    pub(super) fn mark_bar(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let Some(m) = &self.view.marking else { return };
        let (now, colour, signature) = (m.tool, m.colour, m.signature.is_some());
        let (mut tool, mut chosen, mut pad) = (now, colour, false);
        let narrow = ctx.screen_rect().width() < 620.0;
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin::symmetric(14, 8));
        egui::TopBottomPanel::bottom("mark").frame(frame).show_separator_line(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (to, icon, word, tip) in [
                    (Tool::Highlight, ico::HIGHLIGHT, "Highlight", "Highlight: drag over words"),
                    (Tool::Pen, ico::PEN, "Pen", "Draw"),
                    (Tool::Note, ico::NOTES, "Note", "Write: click where the words go"),
                    (Tool::Sign, ico::SIGN, "Sign", "Sign: click where the signature goes"),
                ] {
                    if self.button(ui, icon, word, tip, tool == to) {
                        tool = to;
                        pad = to == Tool::Sign && !signature;
                    }
                }
                ui.add_space(8.0);
                let colours = if tool == Tool::Highlight { LIGHT } else { DARK };
                for (i, c) in colours.into_iter().enumerate() {
                    let (rect, response) = ui.allocate_exact_size(vec2(26.0, 30.0), Sense::click());
                    ui.painter().circle_filled(rect.center(), 8.0, paint(c));
                    let edge = if chosen == i { Stroke::new(2.0_f32, self.theme.accent) } else { Stroke::new(1.0_f32, self.theme.line) };
                    ui.painter().circle_stroke(rect.center(), if chosen == i { 11.0 } else { 8.0 }, edge);
                    if response.clicked() {
                        chosen = i;
                    }
                }
                ui.add_space(8.0);
                if self.button(ui, ico::UNDO, "Undo", "Undo the last mark  (Ctrl+Z)", false) {
                    acts.push(Act::Undo);
                }
                if tool == Tool::Sign && signature && !narrow && ui.button("New signature").clicked() {
                    pad = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = egui::Button::new(RichText::new("Save a copy").color(self.theme.on_accent)).fill(self.theme.accent);
                    if ui.add(save).on_hover_text("The first file stays as it is  (Ctrl+S)").clicked() {
                        acts.push(Act::SaveCopy);
                    }
                    if ui.button("Cancel").clicked() {
                        acts.push(Act::Unmark);
                    }
                });
            });
        });
        if tool != now {
            self.end_note();
        }
        if let Some(m) = &mut self.view.marking {
            (m.tool, m.colour) = (tool, chosen);
        }
        if pad {
            self.dialog = Some(Dialog::Sign { lines: Vec::new() });
        }
    }

    /// The field a signature is drawn in.
    pub(super) fn pad(ui: &mut Ui, lines: &mut Vec<Vec<Pos2>>) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 170.0), Sense::drag());
        ui.painter().rect_filled(rect, 6.0, Color32::WHITE);
        let base = rect.bottom() - 40.0;
        ui.painter().hline(rect.shrink(18.0).x_range(), base, Stroke::new(1.0_f32, Color32::from_gray(200)));
        if response.is_pointer_button_down_on()
            && let Some(at) = response.interact_pointer_pos()
        {
            let at = (at.clamp(rect.min, rect.max) - rect.min).to_pos2();
            if ui.input(|i| i.pointer.any_pressed()) {
                lines.push(vec![at]);
            } else if let Some(line) = lines.last_mut().filter(|l| l.last().is_none_or(|p| p.distance(at) > 0.8)) {
                line.push(at);
            }
        }
        for line in lines.iter() {
            let points: Vec<Pos2> = line.iter().map(|p| rect.min + p.to_vec2()).collect();
            if let [only] = points[..] {
                ui.painter().circle_filled(only, 1.2, paint(DARK[0]));
            }
            ui.painter().add(egui::Shape::line(points, Stroke::new(2.4_f32, paint(DARK[0]))));
        }
    }
}
