//! The menu of what can be done with the file, and the questions it asks.

use super::*;
use crate::{archive, files};

pub(super) enum Dialog {
    Rename { name: String, trouble: String, focus: bool },
    Trash,
    Sign { lines: Vec<Vec<Pos2>> },
    /// Marks would be lost; None closes the window.
    Leave(Option<Box<Act>>),
    Print { printers: Option<Vec<String>>, printer: usize, copies: u32, pages: String },
}

/// What work in the background came to.
pub(super) enum News {
    Say(String),
    Printers(Vec<String>),
    Member(u64, TempDir, PathBuf),
    Trashed(PathBuf),
    /// The words in a picture that was turned so often.
    Read(u64, u8, Vec<pages::Letter>),
    Saved(PathBuf),
}

impl Viewer {
    /// Does the work beside the window, which keeps answering.
    pub(super) fn work(&mut self, ctx: &egui::Context, words: &str, job: impl FnOnce() -> anyhow::Result<News> + Send + 'static) {
        if self.busy.is_some() {
            return self.say("Still busy with the last one");
        }
        self.busy = Some(words.into());
        let (send, ctx) = (self.notice_send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            let _ = send.send(match done {
                Ok(Ok(news)) => news,
                Ok(Err(e)) => News::Say(format!("{e:#}")),
                Err(_) => News::Say("It did not work: the file is damaged".into()),
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn news(&mut self, ctx: &egui::Context, news: News) {
        self.busy = None;
        match news {
            News::Say(words) => self.say(words),
            News::Printers(all) => {
                if let Some(Dialog::Print { printers, .. }) = &mut self.dialog {
                    *printers = Some(all);
                }
            }
            News::Member(generation, dir, file) => {
                // another file may have been opened meanwhile
                if generation == self.generation {
                    let (closed, scroll) = (std::mem::take(&mut self.view.closed), self.view.scroll.y);
                    self.back.push(Back { path: self.path.clone(), closed, scroll, dir });
                    self.open(ctx, file);
                }
            }
            News::Read(generation, turns, letters) => {
                if generation != self.generation || turns != self.view.turns {
                    return;
                }
                if letters.is_empty() {
                    return self.say("No words were found in this picture");
                }
                self.view.words.insert(0, letters);
                self.view.reading = true;
                self.say("Drag over the words, then press Ctrl+C");
            }
            News::Trashed(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if path == self.path {
                    let next = self.neighbour(1);
                    self.loaded = None;
                    self.ahead = None;
                    self.siblings.clear();
                    match next.or_else(|| path.parent().map(Path::to_path_buf)) {
                        Some(p) => self.open(ctx, p),
                        None => ctx.send_viewport_cmd(ViewportCommand::Close),
                    }
                }
                self.say(format!("{name} is in the trash"));
            }
            News::Saved(path) => {
                let words = format!("Saved as {}", path.file_name().unwrap_or_default().to_string_lossy());
                self.siblings.clear();
                // the new file has the marks
                self.view.marks.clear();
                self.open(ctx, path);
                self.say(words);
            }
        }
    }

    pub(super) fn member(&mut self, ctx: &egui::Context, i: usize) {
        let Some(Doc::Listing(l)) = self.loaded.as_ref().map(|l| &l.doc) else { return };
        let Some(e) = l.get(i) else { return };
        let (path, name, generation) = (self.path.clone(), e.raw.clone().unwrap_or_else(|| e.name.clone()), self.generation);
        self.work(ctx, "Opening…", move || archive::member(&path, &name).map(|(dir, file)| News::Member(generation, dir, file)));
    }

    /// From a file in an archive to the archive.
    pub(super) fn go_back(&mut self, ctx: &egui::Context) {
        let Some(back) = self.back.pop() else { return };
        self.loaded = None;
        self.open(ctx, back.path);
        self.view.closed = back.closed;
        self.view.start = Some(back.scroll);
    }

    /// A real file, not one looked at inside an archive.
    pub(super) fn own_file(&self) -> bool {
        self.back.is_empty() && self.path.is_file()
    }

    fn is_archive(&self) -> bool {
        matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Listing(_))) && self.path.is_file()
    }

    fn can_print(&self) -> bool {
        match self.loaded.as_ref().map(|l| &l.doc) {
            Some(Doc::Picture(p)) => !p.ink,
            // comics have no words, and no printer reads their files
            Some(Doc::Pages(p)) => p.words.is_some(),
            _ => false,
        }
    }

    fn shown_picture(&self) -> bool {
        matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Picture(p)) if !p.ink)
    }

    pub(super) fn file_act(&mut self, ctx: &egui::Context, act: Act) {
        let path = self.path.clone();
        match act {
            Act::Extract if self.is_archive() => self.work(ctx, "Extracting…", move || {
                let to = archive::extract(&path)?;
                Ok(News::Say(format!("Extracted to {}", to.display())))
            }),
            Act::Rename if self.own_file() => {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.dialog = Some(Dialog::Rename { name, trouble: String::new(), focus: true });
            }
            Act::Trash if self.own_file() => self.dialog = Some(Dialog::Trash),
            Act::Wallpaper if self.shown_picture() && self.back.is_empty() => self.work(ctx, "Setting the wallpaper…", move || {
                files::wallpaper(&path)?;
                Ok(News::Say("This is the wallpaper now".into()))
            }),
            Act::Print if self.can_print() && self.busy.is_none() => {
                self.dialog = Some(Dialog::Print { printers: None, printer: 0, copies: 1, pages: String::new() });
                self.work(ctx, "Looking for printers…", || Ok(News::Printers(files::printers())));
            }
            Act::Crop if self.can_crop() => {
                let inner = Rect::from_min_max(pos2(0.1, 0.1), pos2(0.9, 0.9));
                self.view.crop = if self.view.crop.is_some() { None } else { Some(inner) };
                (self.view.zoom, self.view.pan) = (0.0, Vec2::ZERO);
            }
            Act::Mark if self.can_mark() => self.mark_tools(),
            Act::Unmark => {
                self.view.marks.clear();
                self.view.marking = None;
            }
            Act::Undo => self.undo_mark(),
            Act::ReadWords => self.read_words(ctx),
            Act::Grid => self.show_grid(ctx),
            Act::SaveCopy if self.view.marking.is_some() => self.save_marks(ctx),
            Act::SaveCopy if self.can_crop() && (self.view.crop.is_some() || self.view.turns > 0) => {
                let part = self.view.crop.map(|r| [r.min.x, r.min.y, r.max.x, r.max.y]);
                let turns = self.view.turns;
                self.work(ctx, "Saving…", move || files::save_copy(&path, turns, part).map(News::Saved));
            }
            _ => {}
        }
    }

    pub(super) fn menu(&mut self, ui: &mut Ui, narrow: bool, acts: &mut Vec<Act>) {
        let text = if self.icons { RichText::new(ico::MORE).font(theme::icon(19.0)) } else { RichText::new("More") };
        let button = egui::Button::new(text.color(self.theme.dim)).fill(Color32::TRANSPARENT).min_size(vec2(32.0, 30.0));
        let mut rows: Vec<(&str, &str, &str, Act)> = Vec::new();
        if narrow {
            rows.push((ico::OPEN, "Open in another app", "Enter", Act::Default));
            rows.push((ico::COPY, "Copy all of it", "Ctrl+K", Act::CopyContent));
        }
        if self.shown_picture() && self.back.is_empty() && self.can_wallpaper {
            rows.push((ico::WALLPAPER, "Set as wallpaper", "", Act::Wallpaper));
        }
        if self.can_mark() {
            rows.push((ico::HIGHLIGHT, "Mark and sign", "M", Act::Mark));
        }
        if self.shown_picture() || (self.is_scan() && !self.view.scan) {
            let words = if self.view.reading { "Stop choosing words" } else { "Read the words in it" };
            rows.push((ico::SCAN, words, "T", Act::ReadWords));
        }
        if self.shown_picture() && self.back.is_empty() {
            rows.push((ico::GRID, "Folder as small pictures", "G", Act::Grid));
        }
        if self.can_crop() {
            rows.push((ico::CROP, "Crop", "C", Act::Crop));
            if self.view.turns > 0 {
                rows.push((ico::SAVE, "Save a turned copy", "Ctrl+S", Act::SaveCopy));
            }
        }
        if self.is_archive() {
            rows.push((ico::EXTRACT, "Extract all", "Ctrl+E", Act::Extract));
        }
        if self.can_print() {
            rows.push((ico::PRINT, "Print", "Ctrl+P", Act::Print));
        }
        if self.own_file() {
            rows.push((ico::RENAME, "Rename", "F2", Act::Rename));
            rows.push((ico::TRASH, "Move to trash", "Delete", Act::Trash));
        }
        if self.back.is_empty() {
            rows.push((ico::FOLDER, "Show in its folder", "", Act::Folder));
        }
        let menu = egui::menu::menu_custom_button(ui, button, |ui| {
            ui.set_min_width(220.0);
            for (icon, words, key, act) in rows {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, self.round(), self.theme.hover);
                }
                let mut x = rect.left() + 10.0;
                if self.icons {
                    ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, icon, theme::icon(18.0), self.theme.dim);
                    x += 28.0;
                }
                ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, words, FontId::proportional(13.5), self.theme.ink);
                let end = pos2(rect.right() - 10.0, rect.center().y);
                ui.painter().text(end, Align2::RIGHT_CENTER, key, FontId::proportional(12.0), self.theme.dim);
                if response.clicked() {
                    acts.push(act);
                    ui.close_menu();
                }
            }
        });
        menu.response.on_hover_text("More");
    }

    pub(super) fn ask(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let (accent, on_accent, dim) = (self.theme.accent, self.theme.on_accent, self.theme.dim);
        let main = |words: &str| egui::Button::new(RichText::new(words).color(on_accent)).fill(accent);
        let title = |ui: &mut Ui, words: &str| {
            ui.label(RichText::new(words).font(FontId::new(16.0, theme::strong())));
            ui.add_space(8.0);
        };
        let name = self.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (mut close, mut done) = (false, false);
        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin::same(18)).corner_radius(self.round()).stroke(Stroke::new(1.0_f32, self.theme.line));
        let shown = egui::Modal::new(egui::Id::new(("ask", std::mem::discriminant(&dialog)))).frame(frame).show(ctx, |ui| {
            ui.set_width(340.0);
            let word = match &mut dialog {
                Dialog::Rename { name, trouble, focus } => {
                    title(ui, "Rename");
                    let edit = egui::TextEdit::singleline(name).desired_width(f32::INFINITY).margin(vec2(10.0, 7.0));
                    let mut out = edit.background_color(self.theme.raised).show(ui);
                    if std::mem::take(focus) {
                        out.response.request_focus();
                        // the ending stays when the name is typed over
                        let stem = Path::new(name.as_str()).file_stem().map_or(0, |s| s.to_string_lossy().chars().count());
                        let cursor = |i| egui::text::CCursor::new(i);
                        out.state.cursor.set_char_range(Some(egui::text::CCursorRange::two(cursor(0), cursor(stem))));
                        out.state.store(ctx, out.response.id);
                    }
                    if !trouble.is_empty() {
                        ui.label(RichText::new(trouble.as_str()).color(accent));
                    }
                    "Rename"
                }
                Dialog::Sign { lines } => {
                    title(ui, "Draw your signature");
                    Self::pad(ui, lines);
                    ui.add_space(6.0);
                    if ui.button("Start again").clicked() {
                        lines.clear();
                    }
                    if lines.is_empty() { "" } else { "Use it" }
                }
                Dialog::Leave(_) => {
                    title(ui, "Leave without your marks?");
                    ui.label(RichText::new("They are not saved yet. Save a copy to keep them.").color(dim));
                    "Leave"
                }
                Dialog::Trash => {
                    title(ui, "Move to trash?");
                    ui.add(Label::new(RichText::new(name.as_str()).color(dim)).wrap());
                    "Move to trash"
                }
                Dialog::Print { printers, printer, copies, pages } => {
                    title(ui, "Print");
                    match printers {
                        None => {
                            ui.add(egui::Spinner::new().color(accent));
                            ""
                        }
                        Some(all) if all.is_empty() => {
                            ui.label("No printer is set up. Add one in Settings, under Printers.");
                            ""
                        }
                        Some(all) => {
                            egui::Grid::new("print").num_columns(2).spacing(vec2(16.0, 10.0)).show(ui, |ui| {
                                ui.label(RichText::new("Printer").color(dim));
                                egui::ComboBox::from_id_salt("printer").selected_text(&all[*printer]).width(210.0).show_ui(ui, |ui| {
                                    for (i, p) in all.iter().enumerate() {
                                        ui.selectable_value(printer, i, p);
                                    }
                                });
                                ui.end_row();
                                ui.label(RichText::new("Copies").color(dim));
                                ui.add(egui::DragValue::new(copies).range(1..=99));
                                ui.end_row();
                                if matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Pages(_))) {
                                    ui.label(RichText::new("Pages").color(dim));
                                    ui.add(egui::TextEdit::singleline(pages).hint_text("All, or 1-3, 7").desired_width(210.0).margin(vec2(8.0, 5.0)));
                                    ui.end_row();
                                }
                            });
                            if files::page_range(pages).is_none() {
                                ui.label(RichText::new("Write the pages like 1-3, 7").color(accent));
                            }
                            "Print"
                        }
                    }
                }
            };
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !word.is_empty() && ui.add(main(word)).clicked() {
                    done = true;
                }
                if ui.button(if word.is_empty() { "Close" } else { "Cancel" }).clicked() {
                    close = true;
                }
            });
            done |= enter && !word.is_empty() && !close;
        });
        if close || shown.should_close() {
            return;
        }
        if !done {
            self.dialog = Some(dialog);
            return;
        }
        let path = self.path.clone();
        match dialog {
            Dialog::Rename { name, .. } => match files::rename(&path, &name) {
                Ok(to) => {
                    self.renamed(ctx, to);
                }
                Err(e) => self.dialog = Some(Dialog::Rename { name, trouble: format!("{e:#}"), focus: false }),
            },
            Dialog::Sign { lines } => match crate::marks::keep_signature(&lines) {
                Ok(()) => self.signed(),
                Err(e) => self.say(format!("{e:#}")),
            },
            Dialog::Leave(act) => {
                self.view.marks.clear();
                self.view.marking = None;
                match act {
                    Some(act) => self.act(ctx, *act),
                    None => ctx.send_viewport_cmd(ViewportCommand::Close),
                }
            }
            Dialog::Trash => self.work(ctx, "Moving to the trash…", move || files::trash(&path).map(|_| News::Trashed(path))),
            Dialog::Print { printers, printer, copies, pages } => match files::page_range(&pages) {
                Some(range) => self.work(ctx, "Sending to the printer…", move || {
                    let printer = printers.unwrap_or_default().into_iter().nth(printer).unwrap_or_default();
                    files::print(&path, &printer, copies, &range)?;
                    Ok(News::Say(format!("Sent to {printer}")))
                }),
                None => self.dialog = Some(Dialog::Print { printers, printer, copies, pages }),
            },
        }
    }

    /// The same file under a new name: nothing is read again.
    fn renamed(&mut self, ctx: &egui::Context, to: PathBuf) {
        if let Some(at) = places::get(&self.path) {
            places::set(&self.path, None);
            places::set(&to, Some(at));
        }
        self.path = to;
        self.siblings = siblings(&self.path);
        let name = self.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        ctx.send_viewport_cmd(ViewportCommand::Title(name));
        self.say("Renamed");
    }
}
