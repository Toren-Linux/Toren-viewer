//! Pages: finding and choosing words on them, the previews and the contents beside them.

use super::*;
use crate::pages::{self, Letter, Pages};

/// The width of a preview at the side.
const SMALL: f32 = 150.0;
const UNDER: f32 = 28.0;

impl Viewer {
    /// Takes in the words that were read, and finds the query in them.
    pub(super) fn words(&mut self, ctx: &egui::Context, p: &Pages) {
        let scanned = p.scan.iter().flat_map(|s| s.ready.try_iter()).map(|a| (a, true));
        for (answer, scan) in p.words.iter().flat_map(|w| w.ready.try_iter()).map(|a| (a, false)).chain(scanned) {
            let pages::Written { letters, links } = answer.what.unwrap_or_default();
            if scan {
                self.view.scanned.insert(answer.page);
            } else {
                self.view.links.insert(answer.page, links);
            }
            if let Some(query) = self.view.find.as_deref().filter(|q| !q.is_empty()) {
                let new = pages::find(&letters, query).into_iter().map(|(from, to)| (answer.page, from, to));
                let at = self.view.found.partition_point(|f| f.0 < answer.page);
                let first = self.view.found.is_empty();
                let count = self.view.found.len();
                self.view.found.splice(at..at, new);
                let more = self.view.found.len() - count;
                self.view.hits = (0..self.view.found.len()).collect();
                if first && more > 0 {
                    self.view.go = Some(0);
                } else if !first && at <= self.view.hit {
                    self.view.hit += more;
                }
            }
            self.view.words.insert(answer.page, letters);
        }
        self.read_scans(ctx, p);
        if self.view.copy_all && self.view.words.len() == p.sizes.len() {
            self.view.copy_all = false;
            let all: Vec<String> = (0..p.sizes.len()).filter_map(|i| self.view.words.get(&i)).map(|l| pages::plain(l)).collect();
            let all = all.join("\n\n");
            if all.trim().is_empty() {
                return self.say("This is a scan: choose Read the words in the menu first");
            }
            ctx.copy_text(all);
            self.say("Copied");
        }
    }

    /// Pages without words are pictures of pages.
    pub(super) fn is_scan(&self) -> bool {
        !self.view.words.is_empty() && self.view.words.values().all(|l| l.iter().all(|l| l.c.is_whitespace()))
    }

    /// Asks for the pictures of pages to be read, the page on screen first.
    fn read_scans(&mut self, ctx: &egui::Context, p: &Pages) {
        let Some(scan) = p.scan.as_ref().filter(|_| self.view.scan) else { return };
        let bare = |(i, l): (&usize, &Vec<Letter>)| (l.is_empty() && !self.view.scans_asked.contains(i)).then_some(*i);
        let mut list: Vec<usize> = self.view.words.iter().filter_map(bare).collect();
        list.sort_by_key(|i| std::cmp::Reverse(i.abs_diff(self.view.page)));
        for i in list {
            self.view.scans_asked.insert(i);
            scan.request(i, ctx);
        }
    }

    /// The words in the picture, or in every page that is only a picture.
    pub(super) fn read_words(&mut self, ctx: &egui::Context) {
        if !self.can_read {
            return self.say("Install tesseract-ocr to read the words in pictures");
        }
        let Some(loaded) = self.loaded.take() else { return };
        match &loaded.doc {
            Doc::Pages(p) if p.scan.is_some() => {
                self.view.scan = true;
                self.all_words(ctx, p);
            }
            Doc::Picture(p) if !p.ink => {
                if self.view.reading {
                    self.end_reading();
                } else {
                    let [w, h] = p.frames[self.view.frame].0.size;
                    let bytes = p.frames[self.view.frame].0.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
                    let (turns, generation, points) = (self.view.turns, self.generation, ctx.pixels_per_point());
                    self.work(ctx, "Reading the words…", move || {
                        let image = image::RgbaImage::from_raw(w as u32, h as u32, bytes).unwrap_or_default();
                        let mut letters = crate::ocr::read(&files::cut(image.into(), turns, None))?;
                        for l in &mut letters {
                            l.rect = l.rect / points;
                        }
                        Ok(News::Read(generation, turns, letters))
                    });
                }
            }
            _ => {}
        }
        self.loaded = Some(loaded);
    }

    pub(super) fn end_reading(&mut self) {
        self.view.reading = false;
        self.view.pick = None;
        self.view.words.clear();
    }

    /// Asks for the words of every page not read yet, the first page first.
    pub(super) fn all_words(&mut self, ctx: &egui::Context, p: &Pages) {
        let Some(words) = &p.words else { return };
        for i in (0..p.sizes.len()).rev() {
            if !self.view.words.contains_key(&i) {
                self.view.words_asked.insert(i);
                words.request(i, ctx);
            }
        }
    }

    pub(super) fn find_in_pages(&mut self, query: &str) {
        let mut read: Vec<_> = self.view.words.iter().collect();
        read.sort_by_key(|w| w.0);
        self.view.found =
            read.into_iter().flat_map(|(page, l)| pages::find(l, query).into_iter().map(|(from, to)| (*page, from, to))).collect();
        self.view.hits = (0..self.view.found.len()).collect();
    }

    /// Where a found word or a chapter is, as a page and the points above it there.
    pub(super) fn jump_to(&mut self, p: &Pages) -> Option<(usize, f32)> {
        if let Some(go) = self.view.go.take() {
            let (page, from, _) = *self.view.found.get(go)?;
            let top = self.view.words.get(&page)?.get(from)?.rect.top();
            self.view.jump = Some((page, top - self.view.scroll_view.y / 3.0 / self.view.scroll_scale.max(0.05)));
        }
        let (page, y) = self.view.jump.take()?;
        Some((page.min(p.sizes.len() - 1), y))
    }

    /// Dragging over the words chooses them.
    pub(super) fn choose(&mut self, ui: &Ui, response: &egui::Response, places: &[(usize, Rect)], zoom: f32) {
        let spot = |at: Pos2, words: &HashMap<usize, Vec<Letter>>| -> Option<(usize, usize)> {
            let far = |r: &Rect| (r.top() - at.y).max(at.y - r.bottom()).max(0.0);
            let (page, place) = places.iter().min_by(|a, b| far(&a.1).total_cmp(&far(&b.1)))?;
            let on = (at - place.min) / zoom;
            Some((*page, pages::nearest(words.get(page)?, on.x, on.y)?))
        };
        if let Some(at) = response.hover_pos()
            && let Some((page, place)) = places.iter().find(|p| p.1.contains(at))
            && let Some(letters) = self.view.words.get(page)
        {
            let on = ((at - place.min) / zoom).to_pos2();
            if letters.iter().any(|l| l.rect.contains(on)) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
            let link = self.view.links.get(page).and_then(|l| l.iter().find(|l| l.0.contains(on))).filter(|_| self.view.marking.is_none());
            if let Some((_, link)) = link.cloned() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                // where it leads is said before it is clicked
                response.clone().on_hover_text_at_pointer(link.to_string());
                if response.clicked() {
                    self.view.pick = None;
                    match link {
                        pages::Link::Page(page, y) => self.view.jump = Some((page, y)),
                        pages::Link::Web(to) => self.start("xdg-open", to),
                    }
                    return;
                }
            }
        }
        if response.drag_started()
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            self.view.pick = spot(at, &self.view.words).map(|s| [s, s]);
        }
        if response.dragged()
            && let Some(at) = response.interact_pointer_pos()
        {
            if let (Some(pick), Some(to)) = (&mut self.view.pick, spot(at, &self.view.words)) {
                pick[1] = to;
            }
            // past the edge the pages follow
            let clip = ui.clip_rect();
            let past = (clip.top() - at.y).max(0.0) - (at.y - clip.bottom()).max(0.0);
            if past != 0.0 {
                ui.scroll_with_delta(vec2(0.0, past.clamp(-40.0, 40.0)));
                ui.ctx().request_repaint();
            }
        }
        if response.double_clicked()
            && let Some((page, at)) = response.interact_pointer_pos().and_then(|p| spot(p, &self.view.words))
        {
            let letters = &self.view.words[&page];
            let gap = |l: &Letter| l.c.is_whitespace();
            let from = letters[..at].iter().rposition(gap).map_or(0, |i| i + 1);
            let to = letters[at..].iter().position(gap).map_or(letters.len(), |i| at + i);
            self.view.pick = Some([(page, from), (page, to)]);
        } else if response.clicked() {
            self.view.pick = None;
        }
        if self.highlighting() && (response.drag_stopped() || response.double_clicked()) {
            self.highlight_picked();
        }
    }

    /// The chosen part of a page: the first letter and the one after the last.
    pub(super) fn picked(&self, page: usize) -> Option<&[Letter]> {
        let [a, b] = self.view.pick?;
        let (from, to) = (a.min(b), a.max(b));
        let letters = self.view.words.get(&page).filter(|_| (from.0..=to.0).contains(&page))?;
        let start = if page == from.0 { from.1 } else { 0 };
        let end = if page == to.0 { to.1 } else { letters.len() };
        letters.get(start..end).filter(|l| !l.is_empty())
    }

    pub(super) fn picked_words(&self) -> Option<String> {
        let [a, b] = self.view.pick?;
        let parts: Vec<String> = (a.0.min(b.0)..=a.0.max(b.0)).filter_map(|i| self.picked(i)).map(pages::plain).collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    /// The bars over found and chosen words. Paper is white in every theme, so these
    /// colours are the same in all of them.
    pub(super) fn marks(&self, ui: &Ui, page: usize, place: Rect, zoom: f32) {
        let bar = |letters: &[Letter], colour: Color32| {
            for r in pages::lines(letters) {
                let r = Rect::from_min_max(place.min + r.min.to_vec2() * zoom, place.min + r.max.to_vec2() * zoom);
                ui.painter().rect_filled(r.expand(1.0), 2.0, colour);
            }
        };
        let Some(letters) = self.view.words.get(&page) else { return };
        let first = self.view.found.partition_point(|f| f.0 < page);
        for (i, (_, from, to)) in self.view.found.iter().enumerate().skip(first).take_while(|f| f.1.0 == page) {
            let now = i == self.view.hit;
            bar(&letters[*from..*to], Color32::from_rgba_unmultiplied(255, 170, 0, if now { 100 } else { 45 }));
        }
        if let Some(picked) = self.picked(page) {
            bar(picked, Color32::from_rgba_unmultiplied(60, 130, 255, 80));
        }
    }

    pub(super) fn previews(&mut self, ui: &mut Ui, p: &Pages) {
        let widest = p.sizes.iter().map(|s| s[0]).fold(1.0, f32::max);
        let scale = SMALL / widest;
        let tops = page_tops(&p.sizes, scale, UNDER);
        let high = tops.last().zip(p.sizes.last()).map_or(0.0, |(t, s)| t + s[1] * scale + UNDER);
        let want = scale * ui.ctx().pixels_per_point();
        let mut area = ScrollArea::vertical().id_salt("previews").auto_shrink(false);
        // follows the page that is read
        if self.view.preview != Some(self.view.page) && !self.view.preview_held {
            let top = tops[self.view.page.min(tops.len() - 1)];
            area = area.vertical_scroll_offset((top - ui.available_height() / 3.0).max(0.0));
        }
        self.view.preview = Some(self.view.page);
        self.view.preview_held = false;
        area.show_viewport(ui, |ui, seen| {
            let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
            let first = tops.partition_point(|t| *t < seen.top()).saturating_sub(1);
            let mut shown = first..first;
            for (i, top) in tops.iter().enumerate().skip(first).take_while(|t| *t.1 < seen.bottom()) {
                shown.end = i + 1;
                let size = vec2(p.sizes[i][0], p.sizes[i][1]) * scale;
                let place = Rect::from_min_size(pos2(all.center().x - size.x / 2.0, all.top() + top), size);
                let response = ui.interact(place.expand(4.0), ui.id().with(("preview", i)), Sense::click());
                ui.painter().rect_filled(place, 2.0, Color32::WHITE);
                if let Some(t) = self.view.previews.get(&i) {
                    ui.painter().image(t.id(), place, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                } else if self.view.previews_asked.insert(i) {
                    p.request(i, want, true, ui.ctx());
                }
                let on = i == self.view.page;
                if on || response.hovered() {
                    let line = Stroke::new(2.0_f32, if on { self.theme.accent } else { self.theme.dim });
                    ui.painter().rect_stroke(place.expand(3.0), 4.0, line, egui::StrokeKind::Outside);
                }
                let under = pos2(place.center().x, place.bottom() + 14.0);
                let ink = if on { self.theme.accent } else { self.theme.dim };
                ui.painter().text(under, Align2::CENTER_CENTER, i + 1, FontId::proportional(12.0), ink);
                if response.clicked() {
                    self.view.jump = Some((i, 0.0));
                    self.view.preview_held = true;
                }
            }
            // far ones give their memory back
            let near = |i: usize| i + 30 > shown.start && i < shown.end + 30;
            self.view.previews.retain(|i, _| near(*i));
            self.view.previews_asked.retain(|i| near(*i));
        });
    }

    /// The headings of a document: depth, words, and where they lead.
    pub(super) fn headings(doc: &Doc) -> Vec<(usize, String, usize)> {
        match doc {
            Doc::Pages(p) => p.contents.iter().map(|c| (c.depth, c.title.clone(), c.page)).collect(),
            Doc::Rich { blocks, .. } => {
                let head = |(i, b): (usize, &Block)| match b {
                    Block::Heading(n, _) => Some((n.saturating_sub(1) as usize, words_of(b), i)),
                    _ => None,
                };
                blocks.iter().enumerate().filter_map(head).filter(|h| !h.1.trim().is_empty()).collect()
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn contents(&mut self, ui: &mut Ui, doc: &Doc) {
        let row = 28.0;
        let pages = matches!(doc, Doc::Pages(_));
        let at = if pages { self.view.page } else { self.view.rich_anchor.map_or(0, |a| a.0) };
        let now = self.view.headings.partition_point(|h| h.2 <= at).checked_sub(1);
        let mut go = None;
        ScrollArea::vertical().id_salt("contents").auto_shrink(false).show_rows(ui, row, self.view.headings.len(), |ui, range| {
            for i in range {
                let (depth, title, to) = &self.view.headings[i];
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, row), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, self.round(), self.theme.hover);
                }
                let left = rect.left() + 10.0 + (*depth).min(8) as f32 * 14.0;
                let right = rect.right() - if pages { 40.0 } else { 6.0 };
                let ink = if now == Some(i) { self.theme.accent } else { self.theme.ink };
                clipped(ui, Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())), title, FontId::proportional(13.5), ink);
                if pages {
                    let end = pos2(rect.right() - 8.0, rect.center().y);
                    ui.painter().text(end, Align2::RIGHT_CENTER, to + 1, FontId::proportional(12.0), self.theme.dim);
                }
                if response.on_hover_text(title).clicked() {
                    go = Some(*to);
                }
            }
        });
        if let Some(to) = go {
            if pages {
                self.view.jump = Some((to, 0.0));
            } else {
                self.view.source = false;
                self.view.go = Some(to);
            }
        }
    }

    pub(super) fn locked(&mut self, ui: &mut Ui, wrong: bool, acts: &mut Vec<Act>) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 110.0).max(20.0));
            if self.icons {
                ui.label(RichText::new(ico::LOCK).font(theme::icon(44.0)).color(self.theme.dim));
            }
            ui.add_space(6.0);
            ui.label(RichText::new("This PDF is protected with a password").font(FontId::new(17.0, theme::strong())));
            ui.add_space(10.0);
            let edit = egui::TextEdit::singleline(&mut self.view.password).password(true).hint_text("Password").desired_width(240.0);
            let edit = ui.add(edit.margin(vec2(10.0, 7.0)).background_color(self.theme.raised));
            if std::mem::take(&mut self.view.focus_password) {
                edit.request_focus();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(8.0);
            if (ui.button("Open").clicked() || enter) && !self.view.password.is_empty() {
                acts.push(Act::Unlock);
            }
            if wrong {
                ui.add_space(6.0);
                ui.label(RichText::new("That password did not open it").color(self.theme.accent));
            }
        });
    }
}
