//! Nexti desktop (GPUI). Main MVP client: deck list, study, import; later
//! browse, edit, and pairing with your own agent over ACP. Works fully local
//! with no account. Everything here goes through `nexti_store::Collection`,
//! the same core operations the CLI, REST and MCP use.

mod card_view;
mod markdown;
mod pairing;
mod theme;
mod ui;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use gpui::ScrollHandle;
use gpui::{
    App, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, PathPromptOptions, Pixels, Rgba,
    SharedString, Window, WindowBounds, WindowOptions, canvas, div, prelude::*, px, relative, size,
};
use gpui_platform::application;
use nexti_core::study::DayClock;
use nexti_core::{Actor, ChangeId, DeckId, Rating};
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, DeckSummary, Proposal, StudyCard};
use time::{OffsetDateTime, UtcOffset};

use card_view::{CardView, FromWeb};
use pairing::PairState;
use theme::{RADIUS_LG, RADIUS_MD, RADIUS_SM, Theme, UI_FONT};

enum Screen {
    Decks,
    Study(Box<Study>),
    Proposals,
    Pair,
}

struct Study {
    deck: DeckId,
    deck_name: String,
    current: Option<StudyCard>,
    answer_shown: bool,
    shown_at: Instant,
    /// Cards answered in this session, for the progress bar.
    answered: u32,
}

struct Nexti {
    col: Collection,
    collection_path: PathBuf,
    screen: Screen,
    decks: Vec<DeckSummary>,
    card_view: Option<Rc<CardView>>,
    web_ready: bool,
    focus: FocusHandle,
    notice: Option<SharedString>,
    card_bounds: Rc<RefCell<Bounds<Pixels>>>,
    proposals: Vec<Proposal>,
    data_version: i64,
    pairing: PairState,
    theme: Theme,
    /// Highlighted row in the deck list (keyboard selection).
    selected: usize,
    /// Parent decks whose subdecks are hidden in the deck list.
    collapsed: HashSet<DeckId>,
    /// Set once the deck list has been folded for the first time.
    folded_once: bool,
    deck_scroll: ScrollHandle,
}

impl Nexti {
    fn now() -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn refresh_decks(&mut self) {
        match self.col.deck_list(Self::now()) {
            Ok(d) => {
                self.decks = d;
                // Start with big trees folded to their top level, as a
                // tidy overview; the user unfolds what they want.
                if !self.folded_once && !self.decks.is_empty() {
                    self.folded_once = true;
                    self.collapsed = (0..self.decks.len())
                        .filter(|&i| self.has_children(i))
                        .map(|i| self.decks[i].id)
                        .collect();
                }
                self.selected = self.selected.min(self.decks.len().saturating_sub(1));
                self.reveal_selected();
            }
            Err(e) => self.notice = Some(format!("Could not read decks: {e}").into()),
        }
        match self.col.proposals() {
            Ok(p) => self.proposals = p,
            Err(e) => self.notice = Some(format!("Could not read proposals: {e}").into()),
        }
        self.data_version = self.col.data_version().unwrap_or(self.data_version);
    }

    /// Pick up changes other processes (an agent over MCP, the CLI) wrote.
    fn poll_collection(&mut self, cx: &mut Context<Self>) {
        let Ok(version) = self.col.data_version() else {
            return;
        };
        if version == self.data_version {
            return;
        }
        let before = self.proposals.len();
        self.refresh_decks();
        let after = self.proposals.len();
        if after > before {
            let who = self
                .proposals
                .last()
                .map(|p| actor_name(&p.change.actor))
                .unwrap_or_default();
            self.notice =
                Some(format!("{who} proposed changes: {after} waiting for review (P)").into());
        }
        cx.notify();
    }

    fn open_proposals(&mut self, cx: &mut Context<Self>) {
        self.refresh_decks();
        self.screen = Screen::Proposals;
        cx.notify();
    }

    fn decide(&mut self, id: Option<ChangeId>, accept: bool, cx: &mut Context<Self>) {
        let ids: Vec<ChangeId> = match id {
            Some(id) => vec![id],
            None => self.proposals.iter().map(|p| p.change.id).collect(),
        };
        let mut failed = None;
        for id in &ids {
            let r = if accept {
                self.col.accept(*id, Self::now())
            } else {
                self.col.reject(*id)
            };
            if let Err(e) = r {
                failed = Some(e.to_string());
            }
        }
        self.notice = Some(match failed {
            Some(e) => format!("Could not apply a proposal: {e}").into(),
            None if accept => format!("Accepted {} proposal(s)", ids.len()).into(),
            None => format!("Rejected {} proposal(s)", ids.len()).into(),
        });
        self.refresh_decks();
        if self.proposals.is_empty() && matches!(self.screen, Screen::Proposals) {
            self.screen = Screen::Decks;
        }
        cx.notify();
    }

    fn open_deck(&mut self, deck: DeckId, cx: &mut Context<Self>) {
        let deck_name = self
            .decks
            .iter()
            .find(|d| d.id == deck)
            .map(|d| d.name.clone())
            .unwrap_or_default();
        self.screen = Screen::Study(Box::new(Study {
            deck,
            deck_name,
            current: None,
            answer_shown: false,
            shown_at: Instant::now(),
            answered: 0,
        }));
        self.load_next(cx);
    }

    fn back_to_decks(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Decks;
        if let Some(v) = &self.card_view {
            v.clear();
            v.set_visible(false);
        }
        self.refresh_decks();
        cx.notify();
    }

    fn load_next(&mut self, cx: &mut Context<Self>) {
        let Screen::Study(study) = &mut self.screen else {
            return;
        };
        match self.col.next_card(study.deck, Self::now()) {
            Ok(next) => {
                study.current = next;
                study.answer_shown = false;
                study.shown_at = Instant::now();
            }
            Err(e) => self.notice = Some(format!("Could not load the next card: {e}").into()),
        }
        self.show_card();
        cx.notify();
    }

    /// Push the current side of the current card into the webview.
    fn show_card(&self) {
        let Some(view) = &self.card_view else { return };
        match &self.screen {
            Screen::Study(study) if study.current.is_some() => {
                let card = study.current.as_ref().expect("checked");
                let answer_shown = &study.answer_shown;
                view.set_visible(true);
                if self.web_ready {
                    let html = if *answer_shown {
                        &card.rendered.answer
                    } else {
                        &card.rendered.question
                    };
                    let nexti_style = nexti_core::render::is_stock_css(&card.rendered.css);
                    view.show(&card.rendered.css, html, card.card.ordinal, nexti_style);
                }
            }
            _ => {
                view.set_visible(false);
            }
        }
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        if let Screen::Study(study) = &mut self.screen
            && study.current.is_some()
            && !study.answer_shown
        {
            study.answer_shown = true;
            self.show_card();
            cx.notify();
        }
    }

    fn rate(&mut self, rating: Rating, cx: &mut Context<Self>) {
        let Screen::Study(study) = &self.screen else {
            return;
        };
        let (Some(card), true) = (&study.current, study.answer_shown) else {
            return;
        };
        let taken = study
            .shown_at
            .elapsed()
            .min(Duration::from_secs(60))
            .as_millis() as u32;
        if let Err(e) = self
            .col
            .answer(card.card.id, rating, Self::now(), Actor::User, taken)
        {
            self.notice = Some(format!("Could not save the answer: {e}").into());
        } else if let Screen::Study(study) = &mut self.screen {
            study.answered += 1;
        }
        self.load_next(cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        match self.col.undo_last_answer() {
            Ok(Some(_)) => {
                self.notice = Some("Undid the last answer".into());
                if let Screen::Study(study) = &mut self.screen {
                    study.answered = study.answered.saturating_sub(1);
                    self.load_next(cx);
                } else {
                    self.refresh_decks();
                }
            }
            Ok(None) => self.notice = Some("Nothing to undo".into()),
            Err(e) => self.notice = Some(format!("Undo failed: {e}").into()),
        }
        cx.notify();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.import_path(path, cx)).ok();
        })
        .detach();
    }

    fn import_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let media = self.col.media_dir().to_owned();
        let result = import_package(
            &path,
            self.col.store_mut(),
            &media,
            ImportOptions::default(),
        );
        self.notice = Some(match result {
            Ok(r) => {
                let c = &r.counts;
                let mut s = format!(
                    "Imported {}: {} notes, {} cards, {} reviews, {} media files.",
                    r.source,
                    c.notes.imported,
                    c.cards.imported,
                    c.reviews.imported,
                    c.media.imported
                );
                let skipped: usize = r.skipped.iter().map(|i| i.count).sum();
                if skipped > 0 {
                    s.push_str(&format!(" {skipped} items skipped (run `nexti import --dry-run` for the full report)."));
                }
                s.into()
            }
            Err(e) => format!("Import failed: {e:#}").into(),
        });
        self.refresh_decks();
        cx.notify();
    }

    fn handle_key(&mut self, key: &str, mods_secondary: bool, cx: &mut Context<Self>) {
        let studying = matches!(self.screen, Screen::Study(_));
        let on_decks = matches!(self.screen, Screen::Decks);
        match key {
            "j" | "down" if on_decks => self.move_selection(1, cx),
            "k" | "up" if on_decks => self.move_selection(-1, cx),
            "l" | "right" if on_decks => self.unfold_selected(cx),
            "h" | "left" if on_decks => self.fold_selected(cx),
            "enter" | "Enter" if on_decks => {
                if let Some(id) = self.study_target().map(|d| d.id) {
                    self.open_deck(id, cx);
                }
            }
            "z" if mods_secondary => self.undo(cx),
            "u" if studying => self.undo(cx),
            " " | "space" | "enter" | "Enter" => {
                let shown = matches!(&self.screen, Screen::Study(s) if s.answer_shown);
                if shown {
                    self.rate(Rating::Good, cx);
                } else {
                    self.reveal(cx);
                }
            }
            "1" => self.rate(Rating::Again, cx),
            "2" => self.rate(Rating::Hard, cx),
            "3" => self.rate(Rating::Good, cx),
            "4" => self.rate(Rating::Easy, cx),
            "escape" | "Escape" if !matches!(self.screen, Screen::Decks) => self.back_to_decks(cx),
            "i" if !studying => self.import(cx),
            "p" if !studying => self.open_proposals(cx),
            "c" if matches!(self.screen, Screen::Decks) => self.open_pairing(cx),
            "a" if matches!(self.screen, Screen::Proposals) => self.decide(None, true, cx),
            _ => {}
        }
    }

    /// The deck Enter studies: the highlighted one, or the first visible deck
    /// with cards if the highlighted one has none.
    fn study_target(&self) -> Option<&DeckSummary> {
        let has_cards = |d: &&DeckSummary| d.counts.new + d.counts.learning + d.counts.review > 0;
        self.decks
            .get(self.selected)
            .filter(has_cards)
            .or_else(|| {
                self.visible_decks()
                    .into_iter()
                    .map(|i| &self.decks[i])
                    .find(has_cards)
            })
            .or_else(|| self.decks.get(self.selected))
    }

    /// Whether deck `i` has subdecks (the list is in tree order).
    fn has_children(&self, i: usize) -> bool {
        self.decks
            .get(i + 1)
            .is_some_and(|next| next.depth > self.decks[i].depth)
    }

    /// Indices into `decks` of the rows shown: everything not inside a
    /// folded parent.
    fn visible_decks(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.decks.len());
        let mut hide_deeper_than: Option<usize> = None;
        for (i, d) in self.decks.iter().enumerate() {
            if let Some(depth) = hide_deeper_than {
                if d.depth > depth {
                    continue;
                }
                hide_deeper_than = None;
            }
            out.push(i);
            if self.collapsed.contains(&d.id) && self.has_children(i) {
                hide_deeper_than = Some(d.depth);
            }
        }
        out
    }

    /// Index of the parent of deck `i`, if it has one.
    fn parent_of(&self, i: usize) -> Option<usize> {
        let depth = self.decks.get(i)?.depth;
        (0..i).rev().find(|&j| self.decks[j].depth < depth)
    }

    /// If the selection is inside a folded parent, move it to that parent.
    fn reveal_selected(&mut self) {
        while let Some(p) = (0..self.decks.len())
            .rev()
            .filter(|&j| j < self.selected)
            .find(|&j| {
                self.decks[j].depth < self.decks[self.selected].depth
                    && self.collapsed.contains(&self.decks[j].id)
                    && self.is_ancestor(j, self.selected)
            })
        {
            self.selected = p;
        }
    }

    fn is_ancestor(&self, a: usize, mut i: usize) -> bool {
        while let Some(p) = self.parent_of(i) {
            if p == a {
                return true;
            }
            i = p;
        }
        false
    }

    fn toggle_fold(&mut self, id: DeckId, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
        self.reveal_selected();
        cx.notify();
    }

    /// Right / L: unfold the highlighted deck, or step into its first subdeck.
    fn unfold_selected(&mut self, cx: &mut Context<Self>) {
        let i = self.selected;
        if !self.has_children(i) {
            return;
        }
        if !self.collapsed.remove(&self.decks[i].id) {
            self.move_selection(1, cx);
        }
        cx.notify();
    }

    /// Left / H: fold the highlighted deck, or go up to its parent.
    fn fold_selected(&mut self, cx: &mut Context<Self>) {
        let i = self.selected;
        let Some(d) = self.decks.get(i) else { return };
        if self.has_children(i) && !self.collapsed.contains(&d.id) {
            self.collapsed.insert(d.id);
        } else if let Some(p) = self.parent_of(i) {
            self.selected = p;
            self.scroll_to_selected();
        }
        cx.notify();
    }

    fn move_selection(&mut self, by: isize, cx: &mut Context<Self>) {
        let visible = self.visible_decks();
        if visible.is_empty() {
            return;
        }
        let pos = visible
            .iter()
            .position(|&i| i == self.selected)
            .unwrap_or(0) as isize;
        let next = (pos + by).clamp(0, visible.len() as isize - 1) as usize;
        self.selected = visible[next];
        self.scroll_to_selected();
        cx.notify();
    }

    fn scroll_to_selected(&self) {
        if let Some(pos) = self
            .visible_decks()
            .iter()
            .position(|&i| i == self.selected)
        {
            self.deck_scroll.scroll_to_item(pos);
        }
    }

    fn poll_web(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.card_view.clone() else {
            return;
        };
        while let Ok(msg) = view.rx.try_recv() {
            match msg {
                FromWeb::Ready => {
                    self.web_ready = true;
                    view.set_theme(&self.theme);
                    self.show_card();
                }
                FromWeb::Key(k) => {
                    let key = match k.as_str() {
                        " " => "space".to_string(),
                        other => other.to_string(),
                    };
                    self.handle_key(&key, false, cx);
                }
            }
        }
    }

    fn render_decks(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let num = |n: u32, color: Rgba| {
            div()
                .w(px(64.))
                .text_right()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if n == 0 { t.faint } else { color })
                .child(n.to_string())
        };
        let target = self.study_target().map(|d| d.id);
        let visible = self.visible_decks();
        let rows = visible.iter().map(|&i| {
            let d = &self.decks[i];
            let id = d.id;
            let parent = self.has_children(i);
            let folded = self.collapsed.contains(&id);
            let chevron_hover = t.line;
            let name = d.name.rsplit("::").next().unwrap_or(&d.name).to_string();
            let c = d.counts;
            let selected = i == self.selected;
            let hover = t.raised;
            div()
                .id(SharedString::from(format!("deck-{id}")))
                .flex()
                .flex_none()
                .items_center()
                .h(px(44.))
                .px_4()
                .rounded(px(RADIUS_MD))
                .text_sm()
                .cursor_pointer()
                .when(selected, |el| el.bg(t.raised))
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| this.open_deck(id, cx)))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .pl(px(20. * d.depth as f32))
                        .child(
                            div()
                                .id(SharedString::from(format!("fold-{id}")))
                                .flex_none()
                                .size(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(RADIUS_SM))
                                .text_color(t.subtle)
                                .text_xs()
                                .when(parent, |el| {
                                    el.child(if folded { "▸" } else { "▾" })
                                        .hover(move |s| s.bg(chevron_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_fold(id, cx);
                                        }))
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .when(parent, |el| el.font_weight(FontWeight::SEMIBOLD))
                                .child(name),
                        ),
                )
                .child(num(c.new, t.new))
                .child(num(c.learning, t.learning))
                .child(num(c.review, t.due))
                .child(
                    div()
                        .w(px(112.))
                        .flex()
                        .justify_end()
                        .when(target == Some(id), |el| {
                            el.gap_2()
                                .text_xs()
                                .text_color(t.muted)
                                .child("Study")
                                .child(ui::kbd(&t, "Enter"))
                        }),
                )
        });

        let empty = self.decks.is_empty();
        let top: Vec<&DeckSummary> = self.decks.iter().filter(|d| d.depth == 0).collect();
        let (new, learning, review) = top.iter().fold((0, 0, 0), |(n, l, r), d| {
            (n + d.counts.new, l + d.counts.learning, r + d.counts.review)
        });
        let total = new + learning + review;
        let selected = self.study_target().map(|d| (d.id, d.name.clone()));
        let stat = |n: u32, label: &'static str, color: Rgba| {
            div()
                .flex()
                .flex_col()
                .items_end()
                .text_xs()
                .text_color(t.muted)
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(n.to_string()),
                )
                .child(label)
        };

        let today = div()
            .flex()
            .items_center()
            .gap(px(28.))
            .px(px(28.))
            .py(px(24.))
            .rounded(px(RADIUS_LG))
            .bg(t.surface)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.muted)
                            .child("Today"),
                    )
                    .child(
                        div()
                            .text_size(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .child(match total {
                                0 => "All caught up".to_string(),
                                1 => "1 card to study".to_string(),
                                n => format!("{n} cards to study"),
                            }),
                    )
                    .when(!self.proposals.is_empty(), |el| {
                        el.child(div().text_sm().text_color(t.muted).child(format!(
                            "{} agent proposal(s) waiting for review",
                            self.proposals.len()
                        )))
                    }),
            )
            .child(stat(new, "new", t.new))
            .child(stat(learning, "learning", t.learning))
            .child(stat(review, "due", t.due))
            .when_some(selected.filter(|_| total > 0), |el, (id, name)| {
                let short = name.rsplit("::").next().unwrap_or(&name).to_string();
                el.child(
                    ui::primary_button(
                        &t,
                        "study-selected",
                        format!("Study {short}"),
                        Some("Enter"),
                    )
                    .h(px(48.))
                    .px(px(22.))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_deck(id, cx))),
                )
            });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px(px(40.))
            .pt(px(28.))
            .gap(px(24.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().text_xl().font_weight(FontWeight::SEMIBOLD).child("Decks"))
                    .child(
                        ui::button(&t, "pair", "Pair with an agent", Some("C"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_pairing(cx))),
                    )
                    .child(
                        ui::button(&t, "import", "Import", Some("I"))
                            .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                    ),
            )
            .when(!empty, |el| el.child(today))
            .when(!empty, |el| {
                el.child(
                    div()
                        .flex()
                        .px_4()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.subtle)
                        .child(div().flex_1().child("Deck"))
                        .child(div().w(px(64.)).text_right().child("New"))
                        .child(div().w(px(64.)).text_right().child("Learn"))
                        .child(div().w(px(64.)).text_right().child("Due"))
                        .child(div().w(px(112.))),
                )
            })
            .child(
                div()
                    .id("deck-list")
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.deck_scroll)
                    .children(rows),
            )
            .when(empty, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .items_start()
                        .p(px(28.))
                        .rounded(px(RADIUS_LG))
                        .bg(t.surface)
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("No decks yet"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(t.muted)
                                .child("Import an Anki .apkg or .colpkg. Your review history and scheduling come with it."),
                        )
                        .child(
                            ui::primary_button(&t, "import-empty", "Import from Anki", Some("I"))
                                .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                        ),
                )
            })
    }

    /// Navigation down the left side, shown everywhere except while studying.
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        // In light mode the sidebar is already grey, so the active item is white.
        let active_bg = if t.is_dark() { t.raised } else { t.surface };
        let item = |id: &'static str, label: &'static str, active: bool| {
            let hover = t.raised;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .text_sm()
                .cursor_pointer()
                .text_color(if active { t.text } else { t.muted })
                .when(active, |el| el.bg(active_bg))
                .hover(move |s| s.bg(hover))
                .child(div().flex_1().child(label))
        };
        let on_decks = matches!(self.screen, Screen::Decks);
        let on_proposals = matches!(self.screen, Screen::Proposals);
        let on_pair = matches!(self.screen, Screen::Pair);
        let waiting = self.proposals.len();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(220.))
            .h_full()
            .px(px(12.))
            .py(px(18.))
            .gap_1()
            .bg(t.sidebar)
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .pb(px(18.))
                    .child(
                        div()
                            .size(px(26.))
                            .rounded(px(8.))
                            .bg(t.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(t.on_accent)
                            .font_weight(FontWeight::BOLD)
                            .child("N"),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Nexti")),
            )
            .child(
                item("nav-decks", "Decks", on_decks)
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_decks(cx))),
            )
            .child(
                item("nav-proposals", "Proposals", on_proposals)
                    .when(waiting > 0, |el| {
                        el.child(ui::badge(waiting.to_string(), t.on_accent, t.accent))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.open_proposals(cx))),
            )
            .child(
                item("nav-pair", "Pair with an agent", on_pair)
                    .when(self.pairing.active(), |el| {
                        el.child(ui::badge("on", t.on_accent, t.good))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.open_pairing(cx))),
            )
            .child(div().flex_1())
            .child(
                div()
                    .px(px(10.))
                    .text_xs()
                    .text_color(t.subtle)
                    .child("Local collection"),
            )
    }

    fn render_study(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let Screen::Study(study) = &self.screen else {
            unreachable!()
        };
        let card_bounds = self.card_bounds.clone();
        let view = self.card_view.clone();

        let mut path: Vec<&str> = study.deck_name.split("::").collect();
        let leaf = path.pop().unwrap_or_default().to_string();
        let parents = path.join(" / ");
        let header = div()
            .flex()
            .items_center()
            .gap_4()
            .px(px(24.))
            .py(px(14.))
            .child(
                ui::ghost_button(&t, "back", "Decks", Some("Esc"))
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_decks(cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .gap_2()
                    .text_sm()
                    .truncate()
                    .when(!parents.is_empty(), |el| {
                        el.child(div().text_color(t.muted).child(parents.clone()))
                            .child(div().text_color(t.faint).child("/"))
                    })
                    .child(div().font_weight(FontWeight::MEDIUM).child(leaf)),
            )
            .when_some(study.current.as_ref(), |el, card| {
                let c = card.counts;
                el.child(
                    div()
                        .flex()
                        .gap(px(14.))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().text_color(t.new).child(c.new.to_string()))
                        .child(div().text_color(t.learning).child(c.learning.to_string()))
                        .child(div().text_color(t.due).child(c.review.to_string())),
                )
            })
            .child(
                ui::ghost_button(&t, "undo", "Undo", Some("U"))
                    .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
            );

        let remaining = study
            .current
            .as_ref()
            .map(|c| c.counts.new + c.counts.learning + c.counts.review)
            .unwrap_or(0);
        let progress = if study.answered + remaining == 0 {
            0.
        } else {
            study.answered as f32 / (study.answered + remaining) as f32
        };
        let bar = div()
            .mx(px(24.))
            .h(px(2.))
            .bg(t.line)
            .child(div().h_full().w(relative(progress)).bg(t.accent));

        let Some(card) = &study.current else {
            let answered = study.answered;
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .child(header)
                .child(bar)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(28.))
                                .font_weight(FontWeight::BOLD)
                                .child("Done for today"),
                        )
                        .child(div().text_color(t.muted).child(match answered {
                            0 => "Nothing is due in this deck right now.".to_string(),
                            1 => "You reviewed 1 card. Nothing else is due here.".to_string(),
                            n => format!("You reviewed {n} cards. Nothing else is due here."),
                        }))
                        .child(
                            div().pt_3().child(
                                ui::primary_button(&t, "done", "Back to decks", Some("Esc"))
                                    .on_click(cx.listener(|this, _, _, cx| this.back_to_decks(cx))),
                            ),
                        ),
                )
                .into_any_element();
        };

        let footer = if study.answer_shown {
            let buttons = card.intervals.iter().map(|(rating, interval)| {
                let rating = *rating;
                let (label, key, color) = match rating {
                    Rating::Again => ("Again", "1", t.again),
                    Rating::Hard => ("Hard", "2", t.hard),
                    Rating::Good => ("Good", "3 · Space", t.good),
                    Rating::Easy => ("Easy", "4", t.easy),
                };
                // Good is what Space picks, so it is the highlighted default.
                let default = rating == Rating::Good;
                let mut tint = color;
                tint.a = 0.08;
                div()
                    .id(SharedString::from(label))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .w(px(150.))
                    .h(px(76.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if default { color } else { t.line })
                    .bg(t.surface)
                    .when(default, |el| el.bg(tint))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(color))
                    .on_click(cx.listener(move |this, _, _, cx| this.rate(rating, cx)))
                    .child(div().text_xs().text_color(t.muted).child(interval.clone()))
                    .child(
                        div()
                            .text_color(color)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label),
                    )
                    .child(ui::kbd(&t, key))
            });
            div()
                .flex()
                .justify_center()
                .gap_3()
                .children(buttons)
                .into_any_element()
        } else {
            div()
                .flex()
                .justify_center()
                .child(
                    ui::primary_button(&t, "show", "Show answer", Some("Space"))
                        .w(px(420.))
                        .h(px(56.))
                        .text_base()
                        .on_click(cx.listener(|this, _, _, cx| this.reveal(cx))),
                )
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .child(header)
            .child(bar)
            // Card area: GPUI lays it out; the webview is moved over it in prepaint.
            .child(
                div()
                    .flex()
                    .flex_1()
                    .justify_center()
                    .px(px(28.))
                    .py(px(24.))
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(880.))
                            .rounded(px(16.))
                            .bg(t.surface)
                            .overflow_hidden()
                            .child(
                                canvas(
                                    move |bounds, _window, _cx| {
                                        *card_bounds.borrow_mut() = bounds;
                                        if let Some(v) = &view {
                                            v.set_bounds(bounds);
                                        }
                                    },
                                    |_, _, _, _| {},
                                )
                                .size_full(),
                            ),
                    ),
            )
            .child(div().pb(px(20.)).child(footer))
            .into_any_element()
    }
}

impl Nexti {
    fn render_proposals(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let items = self.proposals.iter().map(|p| {
            let id = p.change.id;
            let who = actor_name(&p.change.actor);
            let initial = who.chars().next().unwrap_or('?').to_uppercase().to_string();
            let when = p
                .created_at
                .to_offset(self.col.clock().offset)
                .format(&time::macros::format_description!("[hour]:[minute]"))
                .unwrap_or_default();
            let mut edge = t.good;
            edge.a = 0.9;
            div()
                .flex()
                .flex_col()
                .rounded(px(RADIUS_LG))
                .bg(t.surface)
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(16.))
                        .py(px(12.))
                        .border_b_1()
                        .border_color(t.line)
                        .child(
                            div()
                                .size(px(22.))
                                .rounded(px(RADIUS_SM))
                                .bg(t.accent_soft)
                                .text_color(t.accent)
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(initial),
                        )
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(who))
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .text_color(t.subtle)
                                .child(format!("proposed at {when}")),
                        )
                        .child(
                            ui::button(&t, format!("reject-{}", id.0), "Reject", None).on_click(
                                cx.listener(move |this, _, _, cx| this.decide(Some(id), false, cx)),
                            ),
                        )
                        .child(
                            ui::primary_button(&t, format!("accept-{}", id.0), "Accept", None)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.decide(Some(id), true, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .py(px(6.))
                        .children(p.summary.iter().map(|line| {
                            div()
                                .mx(px(16.))
                                .my(px(4.))
                                .px(px(12.))
                                .py(px(8.))
                                .border_l_2()
                                .border_color(edge)
                                .bg(t.added_bg)
                                .text_sm()
                                .child(line.clone())
                        })),
                )
        });
        let waiting = self.proposals.len();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px(px(40.))
            .pt(px(28.))
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Proposals"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(t.muted)
                                    .child("Changes your agents suggested. Nothing changes until you accept."),
                            ),
                    )
                    .when(waiting > 1, |el| {
                        el.child(
                            ui::primary_button(
                                &t,
                                "accept-all",
                                format!("Accept all {waiting}"),
                                Some("A"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.decide(None, true, cx))),
                        )
                    }),
            )
            .child(
                div()
                    .id("proposal-list")
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(items)
                    .when(waiting == 0, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .p(px(28.))
                                .rounded(px(RADIUS_LG))
                                .bg(t.surface)
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("No proposals waiting"),
                                )
                                .child(div().text_sm().text_color(t.muted).child(
                                    "When an agent connected through `nexti mcp` adds or edits notes, its changes wait here for your OK.",
                                )),
                        )
                    }),
            )
    }
}

fn actor_name(actor: &Actor) -> String {
    match actor {
        Actor::User => "You".into(),
        Actor::Agent { name, .. } => name.clone(),
        Actor::Token { token_id } => format!("Token {token_id}"),
    }
}

impl Render for Nexti {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        self.poll_web(cx);
        let body = match self.screen {
            Screen::Decks => self.render_decks(cx).into_any_element(),
            Screen::Study(_) => self.render_study(cx).into_any_element(),
            Screen::Proposals => self.render_proposals(cx).into_any_element(),
            Screen::Pair => self.render_pairing(cx).into_any_element(),
        };
        let note: SharedString = self
            .notice
            .clone()
            .unwrap_or_else(|| self.collection_path.display().to_string().into());
        let studying = matches!(self.screen, Screen::Study(_));
        let hints: &[(&'static str, &'static str)] = match self.screen {
            Screen::Decks => &[
                ("J K", "move"),
                ("← →", "fold"),
                ("Enter", "study"),
                ("P", "proposals"),
                ("C", "pair"),
                ("I", "import"),
            ],
            Screen::Proposals => &[("A", "accept all"), ("Esc", "back")],
            Screen::Pair => &[("Enter", "send"), ("Esc", "stop / back")],
            Screen::Study(_) => &[],
        };
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(body)
            .child(
                div()
                    .px(px(if studying { 24. } else { 40. }))
                    .py(px(12.))
                    .child(ui::hint_bar(&t, hints, note)),
            );
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _window, cx| {
                if matches!(this.screen, Screen::Pair) && this.pair_key(&e.keystroke, cx) {
                    return;
                }
                let key = e.keystroke.key.clone();
                let secondary = e.keystroke.modifiers.secondary(cx);
                this.handle_key(&key, secondary, cx);
            }))
            .flex()
            .size_full()
            .font_family(UI_FONT)
            .bg(t.base)
            .text_color(t.text)
            .when(!studying, |el| el.child(self.render_sidebar(cx)))
            .child(main)
    }
}

fn collection_path() -> Result<PathBuf> {
    if let Some(arg) = std::env::args_os().nth(1) {
        return Ok(arg.into());
    }
    if let Some(path) = std::env::var_os("NEXTI_COLLECTION") {
        return Ok(path.into());
    }
    let dirs = directories::ProjectDirs::from("", "", "nexti")
        .context("no home folder; pass a collection path")?;
    Ok(dirs.data_dir().join("collection.nexti"))
}

/// The card webview (WebKitGTK through wry) can only embed into an X11
/// window, so on a Wayland desktop run the whole app through XWayland: hide
/// the Wayland socket from GPUI and tell GTK to use X11. Native Wayland
/// support comes with a different card host (see docs/linux.md).
#[cfg(target_os = "linux")]
fn prefer_xwayland() {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    if wayland && x11 && std::env::var_os("NEXTI_NATIVE_WAYLAND").is_none() {
        // SAFETY: called first thing in main, before any other thread exists.
        unsafe {
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::set_var("GDK_BACKEND", "x11");
        }
    } else if wayland && !x11 {
        eprintln!(
            "nexti: Wayland without XWayland (no DISPLAY); cards may not show. \
             Install xorg-xwayland or see docs/linux.md."
        );
    }
}

/// WebKitGTK's DMA-BUF renderer fails on some GPU drivers (notably NVIDIA's,
/// which logs "Failed to create GBM buffer" and leaves the card area black).
/// Cards are light HTML, so the older shared-memory path costs nothing
/// noticeable; use it unless the user has chosen otherwise.
#[cfg(target_os = "linux")]
fn safe_webkit_renderer() {
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: called first thing in main, before any other thread exists.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
}

fn main() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        prefer_xwayland();
        safe_webkit_renderer();
    }
    // Read the local UTC offset before any threads start (the `time` crate
    // refuses afterwards on some platforms).
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let path = collection_path()?;
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let mut col = Collection::open(&path).with_context(|| format!("opening {}", path.display()))?;
    col.set_clock(DayClock {
        offset,
        rollover_hour: 4,
    });

    #[cfg(target_os = "linux")]
    gtk::init().context("GTK is needed for WebKitGTK on Linux")?;

    application().run(move |cx: &mut App| {
        theme::load_fonts(cx);
        let bounds = Bounds::centered(None, size(px(1000.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let mode = theme::mode_for(window.appearance());
                let card_view =
                    match CardView::new(window, col.media_dir().to_owned(), &Theme::for_mode(mode))
                    {
                        Ok(v) => Some(Rc::new(v)),
                        Err(e) => {
                            eprintln!("card webview unavailable: {e}");
                            None
                        }
                    };
                let view = cx.new(|cx| {
                    cx.observe_window_appearance(window, |this: &mut Nexti, window, cx| {
                        this.theme = Theme::for_mode(theme::mode_for(window.appearance()));
                        if let Some(v) = &this.card_view {
                            v.set_theme(&this.theme);
                        }
                        cx.notify();
                    })
                    .detach();
                    let mut app = Nexti {
                        col,
                        collection_path: path,
                        screen: Screen::Decks,
                        decks: Vec::new(),
                        card_view,
                        web_ready: false,
                        focus: cx.focus_handle(),
                        notice: None,
                        card_bounds: Rc::default(),
                        proposals: Vec::new(),
                        data_version: 0,
                        pairing: PairState::default(),
                        theme: Theme::for_mode(mode),
                        selected: 0,
                        collapsed: HashSet::new(),
                        folded_once: false,
                        deck_scroll: ScrollHandle::new(),
                    };
                    app.refresh_decks();
                    app
                });
                let focus = view.read(cx).focus.clone();
                focus.focus(window, cx);

                // Drain webview messages (and pump GTK on Linux) about once a frame.
                let weak = view.downgrade();
                window
                    .spawn(cx, async move |cx| {
                        let mut tick: u32 = 0;
                        loop {
                            tick = tick.wrapping_add(1);
                            cx.background_executor()
                                .timer(Duration::from_millis(8))
                                .await;
                            #[cfg(target_os = "linux")]
                            while gtk::events_pending() {
                                gtk::main_iteration_do(false);
                            }
                            let alive = cx.update(|_window, cx| {
                                weak.update(cx, |this, cx| {
                                    this.poll_web(cx);
                                    this.poll_pairing(cx);
                                    // About every 1.5s (0.2s while pairing),
                                    // look for agents' writes.
                                    let every = if this.pairing.active() { 25 } else { 200 };
                                    if tick.is_multiple_of(every) {
                                        this.poll_collection(cx);
                                    }
                                })
                                .is_ok()
                            });
                            if !matches!(alive, Ok(true)) {
                                break;
                            }
                        }
                    })
                    .detach();
                view
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
