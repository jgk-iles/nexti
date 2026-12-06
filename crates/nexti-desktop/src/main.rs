//! Nexti desktop (GPUI). Main MVP client: deck list, study, import; later
//! browse, edit, and pairing with your own agent over ACP. Works fully local
//! with no account. Everything here goes through `nexti_store::Collection`,
//! the same core operations the CLI, REST and MCP use.

mod card_view;
mod pairing;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use gpui::{
    App, Bounds, Context, FocusHandle, Hsla, KeyDownEvent, PathPromptOptions, Pixels, SharedString,
    Window, WindowBounds, WindowOptions, canvas, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use nexti_core::study::DayClock;
use nexti_core::{Actor, ChangeId, DeckId, Rating};
use nexti_import::{ImportOptions, import_package};
use nexti_store::{Collection, DeckSummary, Proposal, StudyCard};
use time::{OffsetDateTime, UtcOffset};

use card_view::{CardView, FromWeb};
use pairing::PairState;

const BG: u32 = 0x111318;
const PANEL: u32 = 0x1a1d24;
const BORDER: u32 = 0x2a2d36;
const TEXT: u32 = 0xe8e8ea;
const MUTED: u32 = 0x9a9aa2;
const NEW: u32 = 0x6ea8fe;
const LEARN: u32 = 0xf08c7a;
const DUE: u32 = 0x7ad49a;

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
}

impl Nexti {
    fn now() -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn refresh_decks(&mut self) {
        match self.col.deck_list(Self::now()) {
            Ok(d) => self.decks = d,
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
                    view.show(&card.rendered.css, html, card.card.ordinal);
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
        }
        self.load_next(cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        match self.col.undo_last_answer() {
            Ok(Some(_)) => {
                self.notice = Some("Undid the last answer".into());
                if matches!(self.screen, Screen::Study(_)) {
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
        match key {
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

    fn poll_web(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.card_view.clone() else {
            return;
        };
        while let Ok(msg) = view.rx.try_recv() {
            match msg {
                FromWeb::Ready => {
                    self.web_ready = true;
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
        let rows = self.decks.iter().map(|d| {
            let id = d.id;
            let name = d.name.rsplit("::").next().unwrap_or(&d.name).to_string();
            let c = d.counts;
            let count = |n: u32, color: u32| {
                div()
                    .w(px(56.))
                    .text_right()
                    .text_color(if n == 0 { rgb(0x4a4d56) } else { rgb(color) })
                    .child(n.to_string())
            };
            div()
                .id(SharedString::from(format!("deck-{id}")))
                .flex()
                .items_center()
                .px_4()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PANEL)))
                .on_click(cx.listener(move |this, _, _, cx| this.open_deck(id, cx)))
                .child(
                    div()
                        .flex_1()
                        .pl(px(20. * d.depth as f32))
                        .truncate()
                        .child(name),
                )
                .child(count(c.new, NEW))
                .child(count(c.learning, LEARN))
                .child(count(c.review, DUE))
        });

        let empty = self.decks.is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .p_6()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_xl().child("Decks"))
                    .when(!self.proposals.is_empty(), |el| {
                        el.child(
                            button_owned(
                                "proposals",
                                format!("Review {} proposed (P)", self.proposals.len()),
                            )
                            .bg(rgb(0x3b4a6b))
                            .mr_2()
                            .on_click(cx.listener(|this, _, _, cx| this.open_proposals(cx))),
                        )
                    })
                    .child(
                        button("pair", "Pair with an agent (C)")
                            .mr_2()
                            .on_click(cx.listener(|this, _, _, cx| this.open_pairing(cx))),
                    )
                    .child(
                        button("import", "Import Anki deck… (I)")
                            .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                    ),
            )
            .when(!empty, |el| {
                el.child(
                    div()
                        .flex()
                        .px_4()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(div().flex_1())
                        .child(div().w(px(56.)).text_right().child("New"))
                        .child(div().w(px(56.)).text_right().child("Learn"))
                        .child(div().w(px(56.)).text_right().child("Due")),
                )
            })
            .child(
                div()
                    .id("deck-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .overflow_scroll()
                    .children(rows),
            )
            .when(empty, |el| {
                el.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("No decks yet. Import an Anki .apkg or .colpkg to begin."),
                )
            })
    }

    fn render_study(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Screen::Study(study) = &self.screen else {
            unreachable!()
        };
        let card_bounds = self.card_bounds.clone();
        let view = self.card_view.clone();
        let header = div()
            .flex()
            .items_center()
            .gap_4()
            .px_6()
            .py_3()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                button("back", "← Decks (Esc)")
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_decks(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .child(study.deck_name.replace("::", " › ")),
            )
            .when_some(study.current.as_ref(), |el, card| {
                let c = card.counts;
                el.child(div().text_color(rgb(NEW)).child(c.new.to_string()))
                    .child(div().text_color(rgb(LEARN)).child(c.learning.to_string()))
                    .child(div().text_color(rgb(DUE)).child(c.review.to_string()))
            })
            .child(
                button("undo", "Undo (U)").on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
            );

        let Some(card) = &study.current else {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(div().text_xl().child("Done for today"))
                        .child(
                            div()
                                .text_color(rgb(MUTED))
                                .child("Nothing else is due in this deck. Come back tomorrow."),
                        ),
                )
                .into_any_element();
        };

        let footer = if study.answer_shown {
            let buttons = card.intervals.iter().map(|(rating, interval)| {
                let rating = *rating;
                let (label, key, color) = match rating {
                    Rating::Again => ("Again", "1", 0xe5534b),
                    Rating::Hard => ("Hard", "2", 0xd29922),
                    Rating::Good => ("Good", "3", 0x57ab5a),
                    Rating::Easy => ("Easy", "4", 0x539bf5),
                };
                div()
                    .id(SharedString::from(label))
                    .flex()
                    .flex_col()
                    .items_center()
                    .w(px(110.))
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .hover(|s| s.border_color(rgb(color)))
                    .on_click(cx.listener(move |this, _, _, cx| this.rate(rating, cx)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(interval.clone()),
                    )
                    .child(
                        div()
                            .text_color(rgb(color))
                            .child(format!("{label} ({key})")),
                    )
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
                    button("show", "Show answer (Space)")
                        .w(px(260.))
                        .on_click(cx.listener(|this, _, _, cx| this.reveal(cx))),
                )
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .child(header)
            // Card area: GPUI lays it out; the webview is moved over it in prepaint.
            .child(
                div().flex_1().m_4().rounded_md().overflow_hidden().child(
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
            )
            .child(div().pb_6().pt_2().child(footer))
            .into_any_element()
    }
}

fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    button_owned(id, label)
}

fn button_owned(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    div()
        .id(id)
        .flex()
        .justify_center()
        .px_4()
        .py_2()
        .rounded_md()
        .bg(rgb(BORDER))
        .text_sm()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x363a45)))
        .child(label)
}

impl Nexti {
    fn render_proposals(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.proposals.iter().map(|p| {
            let id = p.change.id;
            let when = p
                .created_at
                .to_offset(self.col.clock().offset)
                .format(&time::macros::format_description!("[hour]:[minute]"))
                .unwrap_or_default();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded_md()
                .bg(rgb(PANEL))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .text_color(rgb(MUTED))
                                .child(format!("From {} at {when}", actor_name(&p.change.actor))),
                        )
                        .child(button_owned(format!("reject-{}", id.0), "Reject").on_click(
                            cx.listener(move |this, _, _, cx| this.decide(Some(id), false, cx)),
                        ))
                        .child(
                            button_owned(format!("accept-{}", id.0), "Accept")
                                .bg(rgb(0x2f6b45))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.decide(Some(id), true, cx)
                                })),
                        ),
                )
                .children(
                    p.summary
                        .iter()
                        .map(|line| div().text_sm().child(line.clone())),
                )
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .p_6()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button("back", "← Decks (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| this.back_to_decks(cx))),
                    )
                    .child(div().flex_1().text_xl().child("Proposed by agents"))
                    .when(self.proposals.len() > 1, |el| {
                        el.child(
                            button("accept-all", "Accept all (A)")
                                .bg(rgb(0x2f6b45))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.decide(None, true, cx)),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Nothing changes in your collection until you accept."),
            )
            .child(
                div()
                    .id("proposal-list")
                    .flex()
                    .flex_col()
                    .gap_3()
                    .flex_1()
                    .overflow_scroll()
                    .children(items),
            )
            .when(self.proposals.is_empty(), |el| {
                el.child(div().text_color(rgb(MUTED)).child("No proposals waiting."))
            })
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
        self.poll_web(cx);
        let body = match self.screen {
            Screen::Decks => self.render_decks(cx).into_any_element(),
            Screen::Study(_) => self.render_study(cx).into_any_element(),
            Screen::Proposals => self.render_proposals(cx).into_any_element(),
            Screen::Pair => self.render_pairing(cx).into_any_element(),
        };
        let notice = self.notice.clone();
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
            .flex_col()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(body)
            .child(
                div()
                    .flex()
                    .px_6()
                    .py_1()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .text_xs()
                    .text_color(Hsla::from(rgb(MUTED)))
                    .child(div().flex_1().truncate().child(
                        notice.unwrap_or_else(|| self.collection_path.display().to_string().into()),
                    )),
            )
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
        let bounds = Bounds::centered(None, size(px(1000.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let card_view = match CardView::new(window, col.media_dir().to_owned()) {
                    Ok(v) => Some(Rc::new(v)),
                    Err(e) => {
                        eprintln!("card webview unavailable: {e}");
                        None
                    }
                };
                let view = cx.new(|cx| {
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
