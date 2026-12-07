//! Pairing panel (M6.4, minimal): chat with the user's own agent over ACP,
//! with its permission questions inline and its proposals beside the chat.
//! Drawn from the app theme and shared `ui` building blocks.

use std::sync::mpsc::Receiver;

use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, Keystroke, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use nexti_acp::{AgentSpec, Event, NextiTools, Pairing, PermissionRequest};

use crate::theme::{RADIUS_LG, RADIUS_MD};
use crate::{Nexti, Screen, actor_name, markdown, ui};

pub enum Entry {
    User(String),
    Agent(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        status: String,
        /// Earlier finished calls of the same tool folded into this line.
        repeats: usize,
    },
    Plan(Vec<String>),
    Notice(String),
}

#[derive(Default)]
pub struct PairState {
    session: Option<Pairing>,
    rx: Option<Receiver<Event>>,
    agent: String,
    entries: Vec<Entry>,
    input: String,
    ready: bool,
    busy: bool,
    permission: Option<PermissionRequest>,
    scroll: ScrollHandle,
}

impl PairState {
    pub fn active(&self) -> bool {
        self.session.is_some()
    }

    /// Fold finished calls of the same tool that sit next to each other
    /// into one line, so five searches in a row read as "search ×5".
    fn fold_repeated_tool(&mut self) {
        let mut out: Vec<Entry> = Vec::with_capacity(self.entries.len());
        for e in self.entries.drain(..) {
            if let (
                Some(Entry::Tool {
                    title: t0,
                    status: s0,
                    repeats,
                    ..
                }),
                Entry::Tool {
                    title: t1,
                    status: s1,
                    repeats: r1,
                    ..
                },
            ) = (out.last_mut(), &e)
                && t0 == t1
                && s0 == "completed"
                && s1 == "completed"
            {
                *repeats += *r1;
                continue;
            }
            out.push(e);
        }
        self.entries = out;
    }

    fn push_text(&mut self, text: &str, thought: bool) {
        match self.entries.last_mut() {
            Some(Entry::Agent(t)) if !thought => t.push_str(text),
            Some(Entry::Thought(t)) if thought => t.push_str(text),
            _ if thought => self.entries.push(Entry::Thought(text.to_owned())),
            _ => self.entries.push(Entry::Agent(text.to_owned())),
        }
    }
}

impl Nexti {
    pub fn open_pairing(&mut self, cx: &mut Context<Self>) {
        self.refresh_decks();
        self.screen = Screen::Pair;
        if let Some(v) = &self.card_view {
            v.set_visible(false);
        }
        cx.notify();
    }

    fn start_pairing(&mut self, spec: AgentSpec, cx: &mut Context<Self>) {
        let tools = NextiTools::locate(self.collection_path.clone());
        // A folder of its own, so a coding agent doesn't wander the user's files.
        let cwd = self
            .collection_path
            .parent()
            .map(|d| d.join("pairing"))
            .unwrap_or_else(std::env::temp_dir);
        let _ = std::fs::create_dir_all(&cwd);
        let pair = &mut self.pairing;
        pair.entries.clear();
        if tools.is_none() {
            pair.entries.push(Entry::Notice(
                "The `nexti` command wasn't found, so the agent can talk but not add cards. \
                 Install it with `cargo install --path crates/nexti-cli`."
                    .into(),
            ));
        }
        match Pairing::start(&spec, &cwd, tools.as_ref()) {
            Ok((session, rx)) => {
                pair.entries
                    .push(Entry::Notice(format!("Starting {}…", spec.name)));
                pair.agent = spec.name;
                pair.session = Some(session);
                pair.rx = Some(rx);
                pair.ready = false;
                pair.busy = false;
            }
            Err(e) => pair.entries.push(Entry::Notice(e.to_string())),
        }
        cx.notify();
    }

    fn stop_pairing(&mut self, cx: &mut Context<Self>) {
        let agent = self.pairing.agent.clone();
        self.pairing.session = None;
        self.pairing.rx = None;
        self.pairing.permission = None;
        self.pairing.busy = false;
        self.pairing.ready = false;
        self.pairing
            .entries
            .push(Entry::Notice(format!("Stopped {agent}.")));
        cx.notify();
    }

    /// Drain agent events; called about once a frame.
    pub fn poll_pairing(&mut self, cx: &mut Context<Self>) {
        let Some(rx) = &self.pairing.rx else { return };
        let mut events = Vec::new();
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }
        if events.is_empty() {
            return;
        }
        let pair = &mut self.pairing;
        for e in events {
            match e {
                Event::Ready { agent } => {
                    pair.ready = true;
                    pair.entries.push(Entry::Notice(format!(
                        "{agent} is ready. Ask for cards on any topic; what it adds waits for you on the right."
                    )));
                }
                Event::Text(t) => pair.push_text(&t, false),
                Event::Thought(t) => pair.push_text(&t, true),
                Event::Tool { id, title, status } => {
                    let existing = pair.entries.iter_mut().rev().find_map(|en| match en {
                        Entry::Tool {
                            id: i,
                            title,
                            status,
                            ..
                        } if *i == id => Some((title, status)),
                        _ => None,
                    });
                    match existing {
                        Some((t, s)) => {
                            *t = title;
                            *s = status;
                        }
                        None => pair.entries.push(Entry::Tool {
                            id,
                            title,
                            status,
                            repeats: 1,
                        }),
                    }
                    pair.fold_repeated_tool();
                }
                Event::Plan(steps) => pair.entries.push(Entry::Plan(steps)),
                Event::Permission(req) => pair.permission = Some(req),
                Event::TurnEnded(reason) => {
                    pair.busy = false;
                    pair.permission = None;
                    if reason == "cancelled" {
                        pair.entries.push(Entry::Notice("Stopped.".into()));
                    }
                }
                Event::Error(e) => {
                    pair.entries.push(Entry::Notice(e));
                    pair.busy = false;
                }
                Event::Exited => {
                    pair.session = None;
                    pair.rx = None;
                    pair.busy = false;
                    pair.ready = false;
                    pair.permission = None;
                    pair.entries
                        .push(Entry::Notice(format!("{} has stopped.", pair.agent)));
                    break;
                }
            }
        }
        self.pairing.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn send_prompt(&mut self, cx: &mut Context<Self>) {
        let pair = &mut self.pairing;
        let text = pair.input.trim().to_owned();
        if text.is_empty() || pair.busy || !pair.ready {
            return;
        }
        if let Some(s) = &pair.session {
            s.prompt(&text);
            pair.entries.push(Entry::User(text));
            pair.input.clear();
            pair.busy = true;
            pair.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn answer(&mut self, option: Option<String>, cx: &mut Context<Self>) {
        if let (Some(req), Some(s)) = (self.pairing.permission.take(), &self.pairing.session) {
            s.answer_permission(req.id, option.as_deref());
        }
        cx.notify();
    }

    /// Keys while the pairing screen is open: the message box gets them.
    /// Returns false for keys the rest of the app should handle.
    pub fn pair_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        if !self.pairing.active() {
            return false;
        }
        let secondary = ks.modifiers.secondary(cx);
        match ks.key.as_str() {
            "escape" => {
                if self.pairing.busy
                    && let Some(s) = &self.pairing.session
                {
                    s.cancel();
                    return true;
                }
                return false;
            }
            "enter" if ks.modifiers.shift => self.pairing.input.push('\n'),
            "enter" => self.send_prompt(cx),
            "backspace" => {
                self.pairing.input.pop();
            }
            "v" if secondary => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.pairing.input.push_str(&text);
                }
            }
            _ if secondary || ks.modifiers.control || ks.modifiers.alt => return false,
            _ => match &ks.key_char {
                Some(c) => self.pairing.input.push_str(c),
                None => return true,
            },
        }
        cx.notify();
        true
    }

    pub fn render_pairing(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let pair = &self.pairing;
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if pair.active() {
                        format!("Pairing with {}", pair.agent)
                    } else {
                        "Pair with an agent".into()
                    }),
            )
            .when(pair.active(), |el| {
                el.child(
                    ui::button(&t, "pair-stop", "Stop agent", None)
                        .on_click(cx.listener(|this, _, _, cx| this.stop_pairing(cx))),
                )
            });

        let chat: gpui::AnyElement = if !pair.active() && pair.entries.is_empty() {
            let choices = AgentSpec::available()
                .into_iter()
                .enumerate()
                .map(|(i, spec)| {
                    let label = format!("Pair with {}", spec.name);
                    let detail = format!("{} {}", spec.command, spec.args.join(" "));
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            (if i == 0 {
                                ui::primary_button(&t, format!("agent-{i}"), label, None)
                            } else {
                                ui::button(&t, format!("agent-{i}"), label, None)
                            })
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.start_pairing(spec.clone(), cx),
                            )),
                        )
                        .child(
                            div()
                                .min_w(px(0.))
                                .truncate()
                                .text_xs()
                                .text_color(t.subtle)
                                .child(detail),
                        )
                });
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().max_w(px(560.)).text_color(t.muted).child(
                    "Your own agent runs on this computer and talks to Nexti over ACP. \
                     It can read your decks and propose cards; nothing changes until you accept.",
                ))
                .children(choices)
                .into_any_element()
        } else {
            let entries = pair.entries.iter().enumerate().map(|(i, e)| match e {
                Entry::User(text) => div()
                    .self_end()
                    .max_w(px(520.))
                    .px_3()
                    .py_2()
                    .rounded(px(RADIUS_LG))
                    .bg(t.accent_soft)
                    .child(text.clone()),
                Entry::Agent(text) => {
                    div()
                        .max_w(px(600.))
                        .child(markdown::render(&t, &format!("pair-md-{i}"), text))
                }
                Entry::Thought(text) => div()
                    .max_w(px(600.))
                    .text_sm()
                    .italic()
                    .text_color(t.subtle)
                    .child(text.clone()),
                Entry::Tool {
                    title,
                    status,
                    repeats,
                    ..
                } => {
                    let mark = match status.as_str() {
                        "completed" => "✓",
                        "failed" => "✗",
                        _ => "…",
                    };
                    let times = if *repeats > 1 {
                        format!(" ×{repeats}")
                    } else {
                        String::new()
                    };
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_sm()
                        .text_color(t.muted)
                        .child(format!("{mark} {title}{times}"))
                }
                Entry::Plan(steps) => div()
                    .flex()
                    .flex_col()
                    .text_sm()
                    .text_color(t.muted)
                    .children(steps.iter().map(|s| div().child(format!("• {s}")))),
                Entry::Notice(text) => div().text_sm().text_color(t.subtle).child(text.clone()),
            });
            div()
                .id("pair-transcript")
                .track_scroll(&pair.scroll)
                .flex()
                .flex_col()
                .gap_3()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .children(entries)
                .into_any_element()
        };

        let permission = pair.permission.as_ref().map(|req| {
            let buttons = req.choices.iter().enumerate().map(|(i, c)| {
                let id = c.option_id.clone();
                let b = if c.kind.starts_with("allow") {
                    ui::primary_button(&t, format!("perm-{i}"), c.label.clone(), None)
                } else {
                    ui::button(&t, format!("perm-{i}"), c.label.clone(), None)
                };
                b.on_click(cx.listener(move |this, _, _, cx| this.answer(Some(id.clone()), cx)))
            });
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(t.accent)
                .bg(t.surface)
                .child(format!("{} wants to: {}", pair.agent, req.title))
                .child(div().flex().gap_2().children(buttons))
        });

        let placeholder = if !pair.active() {
            ""
        } else if !pair.ready {
            "Starting…"
        } else if pair.busy {
            "Working… (Esc to stop)"
        } else {
            "Message (Enter to send, Shift+Enter for a new line)"
        };
        let input = pair.active().then(|| {
            let empty = pair.input.is_empty();
            div()
                .min_h(px(44.))
                .px_3()
                .py_2()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(t.line)
                .bg(t.surface)
                .when(empty, |el| el.text_color(t.subtle).child(placeholder))
                .when(!empty, |el| el.child(format!("{}▏", pair.input)))
        });

        let proposals = self.proposals.iter().map(|p| {
            let id = p.change.id;
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(t.line)
                .bg(t.surface)
                .child(
                    div()
                        .text_xs()
                        .text_color(t.subtle)
                        .child(format!("From {}", actor_name(&p.change.actor))),
                )
                // One line per change so the buttons stay in view; the
                // Proposals screen has the full text.
                .children(
                    p.summary
                        .iter()
                        .take(12)
                        .map(|l| div().min_w(px(0.)).truncate().text_sm().child(l.clone())),
                )
                .when(p.summary.len() > 12, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(t.subtle)
                            .child(format!("and {} more", p.summary.len() - 12)),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .pt_1()
                        .child(
                            ui::primary_button(&t, format!("p-acc-{}", id.0), "Accept", None)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.decide(Some(id), true, cx)
                                })),
                        )
                        .child(
                            ui::button(&t, format!("p-rej-{}", id.0), "Reject", None).on_click(
                                cx.listener(move |this, _, _, cx| this.decide(Some(id), false, cx)),
                            ),
                        ),
                )
        });
        let side = div()
            .w(px(340.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .pl_4()
            .border_l_1()
            .border_color(t.line)
            .child(
                div()
                    .text_sm()
                    .text_color(t.muted)
                    .child(if self.proposals.is_empty() {
                        "Proposals will appear here.".to_string()
                    } else {
                        format!("Waiting for you: {}", self.proposals.len())
                    }),
            )
            .child(
                div()
                    .id("pair-proposals")
                    .flex()
                    .flex_col()
                    .gap_2()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .children(proposals),
            );

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .p_6()
            .gap_3()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .gap_4()
                    .min_h(px(0.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap_3()
                            .min_h(px(0.))
                            .min_w(px(0.))
                            .child(chat)
                            .children(permission)
                            .children(input),
                    )
                    .child(side),
            )
    }
}
