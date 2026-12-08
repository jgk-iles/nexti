//! Nexti's MCP server: tools and read-only resources over the core
//! operations, so an agent (Claude Code, Claude Desktop, any MCP client) can
//! browse the collection, add or edit notes, undo, and run a review session.
//!
//! Writes go through `Collection::submit` and are proposals the user accepts
//! in the app or with `nexti proposals`, unless they turned on Auto mode for
//! that agent or token. Scheduling stays FSRS: a review session records the
//! rating the user agrees to, and FSRS picks the interval.
//!
//! Two kinds of access:
//! - [`Access::Local`]: the user's own file, over stdio or localhost HTTP.
//!   Each call opens the collection afresh, so the desktop app and this
//!   server share the file and see each other's changes. Calls are made as
//!   the agent.
//! - [`Access::Remote`]: a shared collection on the server. Every call must
//!   carry an API token (`Authorization: Bearer`), and its scopes and deck
//!   limits apply.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::render::strip_html;
use nexti_core::{Actor, AgentChannel, CardId, ChangeId, NoteId, NoteTypeKind, Rating};
use nexti_store::{Collection, Scope, TokenInfo};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    ListResourcesResult, PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse,
    ReadResourceResult, Resource, ResourceContents, ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

pub mod http;

const INSTRUCTIONS: &str = "Nexti is a spaced-repetition app (an Anki successor). \
These tools work on the user's collection. Call list_decks and list_note_types \
before adding notes (add_notes creates the deck if it doesn't exist yet), and search_notes to avoid duplicates. Field names are case-sensitive. \
Use preview_card to check how a note renders. add_notes, update_note and undo_changes do not change the \
collection directly: they create a proposal the user reviews and accepts in Nexti, unless \
they turned on Auto mode for you. Tell the user when proposals are waiting. Cloze notes use \
{{c1::answer}} or {{c1::answer::hint}}; math is \\(inline\\) or \\[display\\] LaTeX. \
To quiz the user: review_next shows a card's question; let the user answer; review_reveal shows the back; \
(pass their answer as typed to have type-in cards marked for you) judge their answer, suggest a rating (1 Again, 2 Hard, 3 Good, 4 Easy) and record it with review_answer once they agree. \
FSRS schedules the card. \
When the user is writing a note in Nexti's Add screen, work on that note with them: read it \
with get_editor_note and propose changes with suggest_editor_edit (they appear on the fields \
for the user to accept); don't call add_notes for the note they are writing. Resources: nexti://schema, nexti://search-syntax, nexti://stats, nexti://decks.";

/// Where the collection is and who is calling.
pub enum Access {
    Local {
        collection: PathBuf,
        /// Name recorded on changes; default: the name the client reports.
        agent_name: Option<String>,
        via: AgentChannel,
    },
    Remote {
        /// Finds the collection a token belongs to and checks the token.
        resolve: Resolver,
    },
}

/// Maps a token secret to its collection and token, or None if it is not
/// valid.
pub type Resolver =
    Arc<dyn Fn(&str) -> Result<Option<(Arc<Mutex<Collection>>, TokenInfo)>, String> + Send + Sync>;

#[derive(Clone)]
pub struct NextiMcp {
    access: Arc<Access>,
    tool_router: ToolRouter<Self>,
}

/// Who is making a call.
struct Caller {
    actor: Actor,
    /// Set for remote calls; scopes and deck limits apply.
    token: Option<TokenInfo>,
}

impl Caller {
    fn need(&self, scope: Scope) -> Result<(), String> {
        match &self.token {
            Some(t) if !t.has(scope) => Err(format!(
                "this token lacks the {} scope",
                format!("{scope:?}").to_lowercase()
            )),
            _ => Ok(()),
        }
    }

    fn sees_deck(&self, name: &str) -> bool {
        self.token.as_ref().is_none_or(|t| t.allows_deck_name(name))
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Anki search syntax, e.g. `deck:Spanish tag:verbs -is:suspended`,
    /// `front:*perro*`, `is:due`, `prop:lapses>3`, `rated:7:1`, `a or b`,
    /// `-(x y)`. Empty lists everything. See the search_syntax tool.
    #[serde(default)]
    pub query: String,
    /// At most this many notes (default 50).
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct NoteIdArgs {
    /// The note's id, from search_notes.
    pub id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct RevealArgs {
    /// A card id (from review_next).
    pub card_id: String,
    /// What the user answered, if the card asks for a typed answer (or you
    /// want it marked). Nexti marks it as its study screen does.
    #[serde(default)]
    pub typed: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MarkTypedArgs {
    /// The expected answer. May list alternatives ("a; b"), optional words
    /// ("(yo) hablo") and word choices ("él/ella").
    pub expected: String,
    /// What the learner typed.
    pub typed: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct CardIdArgs {
    /// A card id (from review_next, or search).
    pub card_id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct NewNote {
    /// Field values by field name (from list_note_types). HTML is allowed.
    /// Fields left out are empty.
    pub fields: BTreeMap<String, String>,
    /// Tags, e.g. ["physics", "chapter::3"].
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct CreateDeckArgs {
    /// Full deck name, with `::` between levels, e.g. "Spanish::Restaurant".
    pub name: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddNotesArgs {
    /// Full deck name, e.g. "Science::Physics". A deck that doesn't exist
    /// yet is proposed along with the notes.
    pub deck: String,
    /// Note type name, e.g. "Basic" or "Cloze".
    pub note_type: String,
    pub notes: Vec<NewNote>,
    /// true to only check the notes, without proposing anything.
    #[serde(default)]
    pub dry_run: bool,
    /// Optional key so a retried call is not proposed twice.
    pub idempotency_key: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SuggestEditArgs {
    /// New values for fields of the note in the editor, by field name (from
    /// get_editor_note). HTML is allowed. Fields left out are untouched.
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// If given, replaces the note's tags.
    pub tags: Option<Vec<String>>,
    /// One short sentence on why, shown to the user beside the suggestion.
    #[serde(default)]
    pub reason: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct UpdateNoteArgs {
    /// The note's id, from search_notes.
    pub id: String,
    /// Fields to change, by name. Fields left out keep their value.
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// If given, replaces the note's tags.
    pub tags: Option<Vec<String>>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ChangeTagsArgs {
    /// Note ids, from search_notes.
    pub notes: Vec<String>,
    /// Tags to add.
    #[serde(default)]
    pub add: Vec<String>,
    /// Tags to remove (case is ignored).
    #[serde(default)]
    pub remove: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PreviewArgs {
    pub note_type: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct NoteTypeArgs {
    /// Note type name (or id).
    pub note_type: String,
}

/// A change to a note type. Anything left out stays as it is.
#[derive(Deserialize, JsonSchema)]
pub struct EditNoteTypeArgs {
    /// Note type name (or id).
    pub note_type: String,
    /// New name for the note type.
    pub name: Option<String>,
    /// All fields, in their new order. Each keeps the contents of the
    /// current field named in `from` (or with the same name); a new name
    /// makes an empty field; a field left out is removed with its contents.
    /// Renaming a field updates the templates that use it.
    pub fields: Option<Vec<FieldArg>>,
    /// All card templates, in their new order. Each continues the current
    /// template named in `from` (or with the same name), keeping its cards;
    /// a new name makes a new card type. Cloze types have one template.
    pub templates: Option<Vec<TemplateArg>>,
    /// New CSS shared by every card of this type.
    pub css: Option<String>,
    /// For preview_note_type_edit: a note of this type to render.
    pub sample_note: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct FieldArg {
    pub name: String,
    pub from: Option<String>,
    pub description: Option<String>,
    pub sticky: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TemplateArg {
    pub name: String,
    pub from: Option<String>,
    /// Front template HTML (default: unchanged).
    pub front: Option<String>,
    /// Back template HTML (default: unchanged).
    pub back: Option<String>,
}

impl EditNoteTypeArgs {
    fn edit(&self) -> nexti_store::NoteTypeEdit {
        nexti_store::NoteTypeEdit {
            name: self.name.clone(),
            fields: self.fields.as_ref().map(|fs| {
                fs.iter()
                    .map(|f| nexti_store::FieldEdit {
                        name: f.name.clone(),
                        from: f.from.clone(),
                        description: f.description.clone(),
                        sticky: f.sticky,
                    })
                    .collect()
            }),
            templates: self.templates.as_ref().map(|ts| {
                ts.iter()
                    .map(|t| nexti_store::TemplateEdit {
                        name: t.name.clone(),
                        from: t.from.clone(),
                        front: t.front.clone(),
                        back: t.back.clone(),
                    })
                    .collect()
            }),
            css: self.css.clone(),
        }
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct OcclusionArgs {
    /// The masks, as fractions (0 to 1) of the image's width and height.
    pub masks: Vec<MaskArg>,
    /// true: every mask is covered on every card and you guess one ("hide
    /// all, guess one", the default); false: only the mask being asked is
    /// covered ("hide one, guess one").
    pub hide_all: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MaskArg {
    /// The card this mask is asked on, from 1. Give several masks the same
    /// number to ask them together.
    pub card: u32,
    /// "rect", "ellipse" or "polygon".
    pub shape: String,
    /// Top-left corner (rect, ellipse).
    #[serde(default)]
    pub left: f64,
    #[serde(default)]
    pub top: f64,
    /// Size (rect), or the radii (ellipse, as width/2 and height/2).
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    /// Corner points (polygon), each [x, y].
    #[serde(default)]
    pub points: Vec<[f64; 2]>,
}

#[derive(Deserialize, JsonSchema)]
pub struct HistoryArgs {
    /// How many changes to list, newest first (default 20).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct UndoArgs {
    /// Change ids from `history` to undo.
    pub change_ids: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ChangeArgs {
    /// The change id returned by add_notes or update_note.
    pub change_id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct SessionSummaryArgs {
    /// Deck name (its subdecks are included), from list_decks.
    pub deck: String,
    /// When the session began, RFC 3339 (for example 2026-12-07T21:30:00Z).
    pub since: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReviewNextArgs {
    /// Deck name (its subdecks are included), from list_decks.
    pub deck: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReviewAnswerArgs {
    /// The card from review_next.
    pub card_id: String,
    /// 1 Again (forgot), 2 Hard, 3 Good, 4 Easy. Suggest one from the
    /// user's answer and record it once they agree.
    pub rating: u8,
    /// How long the user took to answer, in milliseconds, if known.
    #[serde(default)]
    pub taken_ms: Option<u32>,
}

#[derive(Serialize)]
struct DeckOut {
    name: String,
    new: u32,
    learning: u32,
    review: u32,
}

fn json(v: &impl Serialize) -> Result<String, String> {
    serde_json::to_string_pretty(v).map_err(|e| e.to_string())
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn parse_id(s: &str) -> Result<uuid::Uuid, String> {
    uuid::Uuid::parse_str(s.trim()).map_err(|_| format!("{s:?} is not a valid id"))
}

fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

/// Plain text of card HTML, for agents: tags stripped, whitespace tidied.
fn text(html: &str) -> String {
    let t = strip_html(&html.replace("<br>", "\n").replace("<br/>", "\n"));
    t.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The bearer token on an HTTP request, if any.
fn bearer(ctx: &RequestContext<RoleServer>) -> Option<String> {
    let parts = ctx.extensions.get::<::http::request::Parts>()?;
    parts
        .headers
        .get(::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(|s| s.trim().to_owned())
}

#[tool_router]
impl NextiMcp {
    /// A server for the user's own collection file, as an agent.
    pub fn new(collection: PathBuf, agent_name: Option<String>, via: AgentChannel) -> Self {
        Self::with_access(Access::Local {
            collection,
            agent_name,
            via,
        })
    }

    /// A server over one shared collection; every call needs a token.
    pub fn remote(col: Arc<Mutex<Collection>>) -> Self {
        let resolve: Resolver = Arc::new(move |secret: &str| {
            let token = col
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .verify_token(secret)
                .map_err(err)?;
            Ok(token.map(|t| (col.clone(), t)))
        });
        Self::with_access(Access::Remote { resolve })
    }

    /// A server where each token picks its own collection (one per user).
    pub fn remote_with(resolve: Resolver) -> Self {
        Self::with_access(Access::Remote { resolve })
    }

    pub fn with_access(access: Access) -> Self {
        Self {
            access: Arc::new(access),
            tool_router: Self::tool_router(),
        }
    }

    /// The collection and the caller for one request.
    fn session(
        &self,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<(Arc<Mutex<Collection>>, Caller), String> {
        match &*self.access {
            Access::Local {
                collection,
                agent_name,
                via,
            } => {
                let col = Collection::open(collection)
                    .map_err(|e| format!("could not open the collection: {e}"))?;
                let name = agent_name.clone().unwrap_or_else(|| {
                    ctx.peer
                        .peer_info()
                        .map(|i| {
                            i.client_info
                                .title
                                .clone()
                                .unwrap_or(i.client_info.name.clone())
                        })
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| "MCP agent".into())
                });
                Ok((
                    Arc::new(Mutex::new(col)),
                    Caller {
                        actor: Actor::Agent { name, via: *via },
                        token: None,
                    },
                ))
            }
            Access::Remote { resolve } => {
                let secret =
                    bearer(ctx).ok_or("this server needs an API token (Authorization: Bearer)")?;
                let (col, token) = resolve(&secret)?.ok_or("unknown or revoked token")?;
                Ok((
                    col,
                    Caller {
                        actor: token.actor(),
                        token: Some(token),
                    },
                ))
            }
        }
    }

    #[tool(description = "List decks with today's due counts (new, learning, review).")]
    async fn list_decks(&self, ctx: RequestContext<RoleServer>) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        who.need(Scope::Read)?;
        json(&decks(col, &who)?)
    }

    #[tool(description = "List note types with their field names and card templates.")]
    async fn list_note_types(&self, ctx: RequestContext<RoleServer>) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        json(&schema(col)?)
    }

    #[tool(
        description = "Get one note type in full: fields (with descriptions), card templates (front and back HTML, and how many cards each has), CSS and how many notes use it. Read this before edit_note_type."
    )]
    async fn get_note_type(
        &self,
        Parameters(a): Parameters<NoteTypeArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let nt = col.note_type(&a.note_type).map_err(err)?;
        let usage = col.note_type_usage(nt.id).map_err(err)?;
        json(&serde_json::json!({
            "id": nt.id.0.to_string(),
            "name": nt.name,
            "kind": if nt.kind == NoteTypeKind::Cloze { "cloze" } else { "standard" },
            "fields": nt.fields.iter().map(|f| serde_json::json!({
                "name": f.name, "description": f.description, "sticky": f.sticky,
            })).collect::<Vec<_>>(),
            "templates": nt.templates.iter().enumerate().map(|(i, t)| serde_json::json!({
                "name": t.name, "front": t.front, "back": t.back,
                "cards": usage.cards.get(i).copied().unwrap_or(0),
            })).collect::<Vec<_>>(),
            "css": nt.css,
            "notes": usage.notes,
        }))
    }

    #[tool(
        description = "Render the cards a note would make if a note type were edited as given (same arguments as edit_note_type), without saving anything. Uses sample_note, or else the type's most recently changed note."
    )]
    async fn preview_note_type_edit(
        &self,
        Parameters(a): Parameters<EditNoteTypeArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let sample = a
            .sample_note
            .as_deref()
            .map(parse_id)
            .transpose()?
            .map(NoteId);
        if let Some(id) = sample {
            let view = col.note(id).map_err(err)?;
            if !view.decks.iter().all(|d| who.sees_deck(d)) {
                return Err("no such note".into());
            }
        }
        let cards = col
            .preview_note_type_edit(&a.note_type, &a.edit(), sample)
            .map_err(err)?;
        json(
            &cards
                .iter()
                .map(|c| serde_json::json!({"question": c.question, "answer": c.answer}))
                .collect::<Vec<_>>(),
        )
    }

    #[tool(
        description = "Change a note type: rename it; add, remove, rename or reorder fields; add, remove, rename, reorder or rewrite card templates; change its CSS. List fields and templates whole, in order. Every note of the type changes with it, so check with preview_note_type_edit first. A template that still has cards cannot be removed. Creates a proposal the user accepts (or applies at once in Auto mode)."
    )]
    async fn edit_note_type(
        &self,
        Parameters(a): Parameters<EditNoteTypeArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        who.need(Scope::Edit)?;
        let op = col
            .update_note_type_op(&a.note_type, &a.edit())
            .map_err(err)?;
        submit(col, &who, vec![op], false, None)
    }

    #[tool(
        description = "Search notes. Returns ids, note type, decks, fields and tags. To check for duplicates, search for the key words of each new card rather than listing a whole deck; to learn a deck's style, a limit of 5 to 10 is plenty."
    )]
    async fn search_notes(
        &self,
        Parameters(a): Parameters<SearchArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let n = a.limit.unwrap_or(50);
        let fetch = if who.token.as_ref().is_some_and(|t| !t.decks.is_empty()) {
            usize::MAX
        } else {
            n
        };
        let notes: Vec<_> = col
            .search_notes(&a.query, fetch)
            .map_err(err)?
            .into_iter()
            .filter(|v| v.decks.iter().all(|d| who.sees_deck(d)))
            .take(n)
            .collect();
        // Compact JSON: results can be long, and agents read them whole.
        serde_json::to_string(&notes).map_err(err)
    }

    #[tool(description = "The full search syntax accepted by search_notes.")]
    async fn search_syntax(&self) -> String {
        nexti_core::search::SYNTAX_HELP.to_owned()
    }

    #[tool(
        description = "Study statistics: true retention over the last 30 days, retention targets, cards by state, today's reviews and a 30-day due forecast."
    )]
    async fn stats(&self, ctx: RequestContext<RoleServer>) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        json(&col.stats(now()).map_err(err)?)
    }

    #[tool(
        description = "Explain in plain language why a card is due when it is (FSRS stability, retention target, recall chance now)."
    )]
    async fn why_due(
        &self,
        Parameters(a): Parameters<CardIdArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let id = visible_card(col, &who, &a.card_id)?;
        col.why_due(id, now()).map_err(err)
    }

    #[tool(description = "Get one note by id.")]
    async fn get_note(
        &self,
        Parameters(a): Parameters<NoteIdArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let note = col.note(NoteId(parse_id(&a.id)?)).map_err(err)?;
        if !note.decks.iter().all(|d| who.sees_deck(d)) {
            return Err("no such note".into());
        }
        json(&note)
    }

    #[tool(
        description = "Add notes to a deck. If the deck doesn't exist yet it is created too (with any missing parents), in the same proposal. Creates one proposal for all of them, which the user accepts in Nexti (applied at once if they enabled Auto mode for you). Returns the change id and status. Several proposals may target the same new deck; it is created once."
    )]
    async fn add_notes(
        &self,
        Parameters(a): Parameters<AddNotesArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        if a.notes.is_empty() {
            return Err("notes is empty".into());
        }
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        let notes = a.notes.into_iter().map(|n| (n.fields, n.tags)).collect();
        let ops = col
            .add_notes_ops(&a.deck, &a.note_type, notes)
            .map_err(err)?;
        submit(col, &who, ops, a.dry_run, a.idempotency_key)
    }

    #[tool(
        description = "Create a deck by its full name, e.g. \"Spanish::Restaurant\" (missing parent decks are created too). Creates a proposal the user accepts. You don't need this before add_notes: add_notes proposes a missing deck itself."
    )]
    async fn create_deck(
        &self,
        Parameters(a): Parameters<CreateDeckArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        let ops = col.create_deck_ops(&a.name).map_err(err)?;
        submit(col, &who, ops, false, None)
    }

    #[tool(
        description = "Change a note's fields and/or tags. Creates a proposal the user accepts (or applies at once in Auto mode)."
    )]
    async fn update_note(
        &self,
        Parameters(a): Parameters<UpdateNoteArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        let id = NoteId(parse_id(&a.id)?);
        let ops = col.update_note_ops(id, &a.fields, a.tags).map_err(err)?;
        submit(col, &who, ops, false, None)
    }

    #[tool(
        description = "Add and/or remove tags on many notes at once. Creates one proposal the user accepts (or applies at once in Auto mode)."
    )]
    async fn change_tags(
        &self,
        Parameters(a): Parameters<ChangeTagsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        let notes = a
            .notes
            .iter()
            .map(|n| parse_id(n).map(NoteId))
            .collect::<Result<Vec<_>, _>>()?;
        let ops = col
            .change_tags_ops(&notes, &a.add, &a.remove)
            .map_err(err)?;
        if ops.is_empty() {
            return Ok("Nothing to change: those notes already have those tags.".into());
        }
        submit(col, &who, ops, false, None)
    }

    #[tool(
        description = "Render how a note would look as cards (question and answer HTML), without saving anything."
    )]
    async fn preview_card(
        &self,
        Parameters(a): Parameters<PreviewArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let cards = col.preview_note(&a.note_type, &a.fields).map_err(err)?;
        json(
            &cards
                .iter()
                .map(|c| serde_json::json!({"question": c.question, "answer": c.answer}))
                .collect::<Vec<_>>(),
        )
    }

    #[tool(
        description = "Build the Occlusion field of an image occlusion note from masks over an image. Then call add_notes with note_type set to the collection's image occlusion type (see list_note_types; if there is none, call add_image_occlusion_note_type first), fields {\"Occlusion\": <this text>, \"Image\": \"<img src=\\\"file.png\\\">\", \"Header\": optional title, \"Back Extra\": optional notes}. The image must already be in the collection's media."
    )]
    async fn image_occlusion_field(
        &self,
        Parameters(a): Parameters<OcclusionArgs>,
    ) -> Result<String, String> {
        use nexti_core::occlusion::{Occlusion, Shape, to_field};
        let hide_all = a.hide_all.unwrap_or(true);
        let masks = a
            .masks
            .into_iter()
            .map(|m| {
                let shape = match m.shape.as_str() {
                    "rect" => Shape::Rect {
                        width: m.width,
                        height: m.height,
                    },
                    "ellipse" => Shape::Ellipse {
                        rx: m.width / 2.0,
                        ry: m.height / 2.0,
                    },
                    "polygon" => Shape::Polygon {
                        points: m.points.iter().map(|p| (p[0], p[1])).collect(),
                    },
                    other => return Err(format!("unknown shape {other:?}")),
                };
                if m.card == 0 {
                    return Err("card numbers start at 1".into());
                }
                Ok(Occlusion {
                    ordinal: m.card,
                    left: m.left,
                    top: m.top,
                    angle: 0.0,
                    shape,
                    occlude_inactive: hide_all,
                    fill: None,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        if masks.is_empty() {
            return Err("masks is empty".into());
        }
        Ok(to_field(&masks))
    }

    #[tool(
        description = "Add Anki's stock Image Occlusion note type to the collection (as a proposal the user accepts). Only needed when list_note_types shows no image occlusion type."
    )]
    async fn add_image_occlusion_note_type(
        &self,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        if let Some(nt) = col.occlusion_note_type().map_err(err)? {
            return Err(format!("the collection already has one: {:?}", nt.name));
        }
        let ops = vec![Op::CreateNoteType {
            note_type: nexti_core::occlusion::stock_note_type(),
        }];
        submit(col, &who, ops, false, None)
    }

    #[tool(
        description = "Check whether a proposed change was accepted, rejected or is still pending."
    )]
    async fn get_change(
        &self,
        Parameters(a): Parameters<ChangeArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let status = col
            .change_status(ChangeId(parse_id(&a.change_id)?))
            .map_err(err)?
            .ok_or("no change with that id")?;
        json(&serde_json::json!({ "change_id": a.change_id, "status": status }))
    }

    #[tool(
        description = "The change log, newest first: what changed, who changed it (the user, an agent, a token), its status and whether it can be undone."
    )]
    async fn history(
        &self,
        Parameters(a): Parameters<HistoryArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        if who.token.as_ref().is_some_and(|t| !t.decks.is_empty()) {
            return Err("a deck-limited token cannot read the whole history".into());
        }
        json(&col.history(a.limit.unwrap_or(20)).map_err(err)?)
    }

    #[tool(
        description = "Undo applied changes by id (from history). Refused if a later change touched the same notes or cards; include that one too. Creates a proposal the user accepts (or applies at once in Auto mode)."
    )]
    async fn undo_changes(
        &self,
        Parameters(a): Parameters<UndoArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let ids = a
            .change_ids
            .iter()
            .map(|s| parse_id(s).map(ChangeId))
            .collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Err("give at least one change id".into());
        }
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        let set = col.undo_change_set(&ids, who.actor.clone()).map_err(err)?;
        submit(col, &who, set.ops, false, None)
    }

    #[tool(
        description = "Read the note the user is writing in Nexti's Add screen: note type, deck, fields in order, tags, how many cards it would make, likely duplicates, and your suggestions still waiting for the user. Returns open: false when no note is open."
    )]
    async fn get_editor_note(&self, ctx: RequestContext<RoleServer>) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let Some(v) = col.draft_view().map_err(err)? else {
            return json(&serde_json::json!({
                "open": false,
                "next": "The user has no note open. Use add_notes to propose new notes instead."
            }));
        };
        if !who.sees_deck(&v.draft.deck) {
            return Err("the note in the editor is in a deck this token can't see".into());
        }
        json(&serde_json::json!({
            "open": true,
            "note_type": v.draft.note_type,
            "cloze": v.cloze,
            "deck": v.draft.deck,
            "editing_existing_note": v.draft.editing.map(|id| id.0.to_string()),
            "fields": v.fields.iter().map(|f| serde_json::json!({
                "name": f.name, "value": f.value, "sticky": f.sticky,
            })).collect::<Vec<_>>(),
            "tags": v.draft.tags,
            "cards": v.cards,
            "duplicate_note_ids": v.duplicates.iter().map(|id| id.0.to_string()).collect::<Vec<_>>(),
            "pending_suggestions": v.suggestions.iter().map(|s| serde_json::json!({
                "from": actor_name(&s.actor), "fields": s.fields, "tags": s.tags, "reason": s.comment,
            })).collect::<Vec<_>>(),
        }))
    }

    #[tool(
        description = "Suggest changes to the note the user is writing in Nexti's Add screen. Each changed field shows on that field for the user to accept or dismiss (written straight in if they enabled Auto mode for you). A new suggestion replaces your earlier one for the same fields. Use this, not add_notes, for the note in the editor."
    )]
    async fn suggest_editor_edit(
        &self,
        Parameters(a): Parameters<SuggestEditArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        if a.fields.is_empty() && a.tags.is_none() {
            return Err("nothing to suggest: give fields and/or tags".into());
        }
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        who.need(Scope::Add)?;
        if let Some(d) = col.draft().map_err(err)?
            && !who.sees_deck(&d.deck)
        {
            return Err("the note in the editor is in a deck this token can't see".into());
        }
        let out = col
            .suggest_draft(who.actor.clone(), a.fields, a.tags, a.reason)
            .map_err(err)?;
        let next = if out.status == "applied" {
            "Written into the note (Auto mode is on for you)."
        } else {
            "Shown on the note; the user accepts or dismisses it."
        };
        json(&serde_json::json!({ "status": out.status, "next": next }))
    }

    #[tool(description = "List changes waiting for the user's review.")]
    async fn list_proposals(&self, ctx: RequestContext<RoleServer>) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let out: Vec<_> = col
            .proposals()
            .map_err(err)?
            .into_iter()
            // A token sees only its own proposals.
            .filter(|p| who.token.is_none() || p.change.actor == who.actor)
            .map(|p| {
                serde_json::json!({
                    "change_id": p.change.id.0.to_string(),
                    "from": actor_name(&p.change.actor),
                    "summary": p.summary,
                    "items": p.items,
                })
            })
            .collect();
        json(&out)
    }

    #[tool(
        description = "What a review session achieved in a deck since a given time: answers and Agains, minutes, cards whose FSRS stability grew the most, cards now lasting over a month, cards due tomorrow, and which days this week had study. Read-only; use it to congratulate the user at the end of a session."
    )]
    async fn session_summary(
        &self,
        Parameters(a): Parameters<SessionSummaryArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Read)?;
        let deck = col.deck_by_name(&a.deck).map_err(err)?;
        if !who.sees_deck(&deck.name) {
            return Err("that deck is outside this token's decks".into());
        }
        let since = OffsetDateTime::parse(&a.since, &time::format_description::well_known::Rfc3339)
            .map_err(|e| format!("since must be an RFC 3339 time: {e}"))?;
        json(&col.session_summary(deck.id, since, now()).map_err(err)?)
    }

    #[tool(
        description = "Start or continue a review session: the next due card in a deck (with subdecks). Returns the card id and its question only; show the question to the user and let them answer before calling review_reveal. Returns null when the deck is done for today."
    )]
    async fn review_next(
        &self,
        Parameters(a): Parameters<ReviewNextArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        who.need(Scope::Review)?;
        let deck = col.deck_by_name(&a.deck).map_err(err)?;
        if !who.sees_deck(&deck.name) {
            return Err("that deck is outside this token's decks".into());
        }
        let Some(c) = col.next_card(deck.id, now()).map_err(err)? else {
            return json(&serde_json::json!(null));
        };
        json(&serde_json::json!({
            "card_id": c.card.id.0.to_string(),
            "question": text(&c.rendered.question),
            "question_html": c.rendered.question,
            "left_today": {"new": c.counts.new, "learning": c.counts.learning, "review": c.counts.review},
            "next_intervals": c.intervals.iter().map(|(r, i)| serde_json::json!({"rating": *r as u8, "interval": i})).collect::<Vec<_>>(),
        }))
    }

    #[tool(
        description = "Show the back of a card from review_next, after the user has answered. Pass what they answered as typed to have Nexti mark it (case, punctuation and spacing never count; accent slips and small typos pass with a note, per the user's settings); the result then has verdict, accepted and suggested_rating (3 Good or 1 Again). Otherwise compare their answer yourself and suggest a rating."
    )]
    async fn review_reveal(
        &self,
        Parameters(a): Parameters<RevealArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &*guard;
        who.need(Scope::Review)?;
        let id = visible_card(col, &who, &a.card_id)?;
        let r = col.render(id).map_err(err)?;
        // Only cards with a {{type:…}} box are marked: their expected
        // answer is known exactly.
        let opts = col.typing_options().map_err(err)?;
        let (answer, grade) = r.answer_with_typed(a.typed.as_deref().unwrap_or(""), opts);
        let mut out = serde_json::json!({
            "card_id": a.card_id,
            "answer": text(&answer),
            "answer_html": answer,
        });
        if let Some(g) = grade {
            out["verdict"] = serde_json::json!(g.verdict);
            out["accepted"] = serde_json::json!(g.accepted);
            out["suggested_rating"] = serde_json::json!(g.suggested_rating as u8);
            out["closest_answer"] = serde_json::json!(g.closest);
        }
        json(&out)
    }

    #[tool(
        description = "Mark a typed answer against an expected answer the way Nexti's study screen does, using the user's typing settings. Returns verdict (correct, accent, typo, wrong), accepted, suggested_rating (3 Good or 1 Again; the user still chooses) and feedback_html. Nothing is saved."
    )]
    async fn mark_typed_answer(
        &self,
        Parameters(a): Parameters<MarkTypedArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let (shared, _who) = self.session(&ctx)?;
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let opts = guard.typing_options().map_err(err)?;
        match nexti_core::typing::grade(&a.expected, &a.typed, opts) {
            Some(g) => json(&serde_json::json!({
                "verdict": g.verdict,
                "accepted": g.accepted,
                "suggested_rating": g.suggested_rating as u8,
                "closest_answer": g.closest,
                "accent_slips": g.accent_slips,
                "edits": g.edits,
                "feedback_html": g.feedback_html,
            })),
            None => Err("nothing was typed".into()),
        }
    }

    #[tool(
        description = "Record the rating for a card the user just reviewed (1 Again, 2 Hard, 3 Good, 4 Easy), once the user agrees with it. FSRS schedules the card; the review shows in history and can be undone."
    )]
    async fn review_answer(
        &self,
        Parameters(a): Parameters<ReviewAnswerArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<String, String> {
        let rating = Rating::from_number(a.rating).ok_or("rating must be 1 to 4")?;
        let (shared, who) = self.session(&ctx)?;
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let col = &mut *guard;
        who.need(Scope::Review)?;
        let id = visible_card(col, &who, &a.card_id)?;
        let out = col
            .answer(
                id,
                rating,
                now(),
                who.actor.clone(),
                a.taken_ms.unwrap_or(0).min(60_000),
            )
            .map_err(err)?;
        json(&serde_json::json!({
            "card_id": a.card_id,
            "next_due": out.card.due.and_then(|d| d.format(&time::format_description::well_known::Rfc3339).ok()),
            "interval_days": out.card.interval_days,
        }))
    }
}

fn visible_card(col: &Collection, who: &Caller, id: &str) -> Result<CardId, String> {
    let id = CardId(parse_id(id)?);
    let card = col.card(id).map_err(|_| "no such card".to_owned())?;
    if let Some(t) = &who.token
        && !col.token_sees_card(t, &card).map_err(err)?
    {
        return Err("no such card".into());
    }
    Ok(id)
}

fn decks(col: &mut Collection, who: &Caller) -> Result<Vec<DeckOut>, String> {
    Ok(col
        .deck_list(now())
        .map_err(err)?
        .into_iter()
        .filter(|d| who.sees_deck(&d.name))
        .map(|d| DeckOut {
            name: d.name,
            new: d.counts.new,
            learning: d.counts.learning,
            review: d.counts.review,
        })
        .collect())
}

fn schema(col: &Collection) -> Result<Vec<serde_json::Value>, String> {
    Ok(col
        .store()
        .note_types()
        .map_err(err)?
        .into_iter()
        .map(|nt| {
            serde_json::json!({
                "name": nt.name,
                "kind": if nt.kind == NoteTypeKind::Cloze { "cloze" } else { "standard" },
                "fields": nt.fields.iter().map(|f| &f.name).collect::<Vec<_>>(),
                "card_templates": nt.templates.iter().map(|t| &t.name).collect::<Vec<_>>(),
            })
        })
        .collect())
}

fn submit(
    col: &mut Collection,
    who: &Caller,
    ops: Vec<Op>,
    dry_run: bool,
    idempotency_key: Option<String>,
) -> Result<String, String> {
    if let Some(t) = &who.token {
        col.check_token_ops(t, &ops).map_err(err)?;
    }
    let change = ChangeSet {
        id: ChangeId::new(),
        actor: who.actor.clone(),
        ops,
        idempotency_key,
    };
    let mode = if dry_run {
        WriteMode::DryRun
    } else {
        WriteMode::Apply
    };
    let out = col.submit(change, mode, now()).map_err(err)?;
    let next = match out.status {
        "proposed" => "Waiting for the user to accept it in Nexti. Check with get_change.",
        "applied" => "Applied (Auto mode is on for you).",
        _ => "Checked only; nothing was saved.",
    };
    json(&serde_json::json!({
        "change_id": out.change_id.0.to_string(),
        "status": out.status,
        "summary": out.summary,
        "next": next,
    }))
}

pub fn actor_name(actor: &Actor) -> String {
    match actor {
        Actor::User => "you".into(),
        Actor::Agent { name, .. } => name.clone(),
        Actor::Token { token_id } => format!("token {token_id}"),
    }
}

const RESOURCES: [(&str, &str, &str, &str); 4] = [
    (
        "nexti://schema",
        "schema",
        "Note types",
        "Note types with their fields and card templates (JSON).",
    ),
    (
        "nexti://search-syntax",
        "search-syntax",
        "Search syntax",
        "The Anki search syntax search_notes accepts.",
    ),
    (
        "nexti://stats",
        "stats",
        "Study statistics",
        "Retention, card counts and a 30-day forecast (JSON).",
    ),
    (
        "nexti://decks",
        "decks",
        "Decks",
        "Decks with today's due counts (JSON).",
    ),
];

#[tool_handler(router = self.tool_router)]
impl ServerHandler for NextiMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_instructions(INSTRUCTIONS)
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(ListResourcesResult::with_all_items(
            RESOURCES
                .iter()
                .map(|(uri, name, title, desc)| {
                    let mime = if *name == "search-syntax" {
                        "text/plain"
                    } else {
                        "application/json"
                    };
                    let mut r = Resource::new(*uri, *name)
                        .with_title(*title)
                        .with_description(*desc);
                    r.mime_type = Some(mime.into());
                    r
                })
                .collect(),
        ))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let uri = request.uri.as_str();
        let fail = |e: String| McpError::invalid_request(e, None);
        let body = match uri {
            "nexti://search-syntax" => nexti_core::search::SYNTAX_HELP.to_owned(),
            "nexti://schema" | "nexti://stats" | "nexti://decks" => {
                let (shared, who) = self.session(&ctx).map_err(fail)?;
                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                let col = &mut *guard;
                who.need(Scope::Read).map_err(fail)?;
                match uri {
                    "nexti://schema" => json(&schema(col).map_err(fail)?),
                    "nexti://stats" => json(&col.stats(now()).map_err(|e| fail(e.to_string()))?),
                    _ => json(&decks(col, &who).map_err(fail)?),
                }
                .map_err(fail)?
            }
            _ => {
                return Err(McpError::resource_not_found(
                    format!("no resource {uri}"),
                    None,
                ));
            }
        };
        let mut contents = ResourceContents::text(body, uri);
        if uri != "nexti://search-syntax"
            && let ResourceContents::TextResourceContents { mime_type, .. } = &mut contents
        {
            *mime_type = Some("application/json".into());
        }
        Ok(ReadResourceResult::new(vec![contents]).into())
    }
}

/// Serve the user's collection over stdio until the client disconnects.
pub fn serve_stdio(
    collection: PathBuf,
    agent_name: Option<String>,
    via: AgentChannel,
) -> anyhow::Result<()> {
    use rmcp::ServiceExt;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let server = NextiMcp::new(collection, agent_name, via)
                .serve(rmcp::transport::stdio())
                .await?;
            server.waiting().await?;
            Ok(())
        })
}
