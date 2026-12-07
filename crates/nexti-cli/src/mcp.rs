//! `nexti mcp`: a local MCP server over stdio, so an agent (Claude Code,
//! Claude Desktop, any MCP client) can browse the collection and add or edit
//! notes. Writes go through `Collection::submit` and are proposals the user
//! accepts in the app or with `nexti proposals`, unless they turned on Auto
//! mode for that agent.
//!
//! Each call opens the collection afresh, so the desktop app and this server
//! can share the file and always see each other's changes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use nexti_core::ops::{ChangeSet, Op, WriteMode};
use nexti_core::{Actor, AgentChannel, ChangeId, NoteId, NoteTypeKind};
use nexti_store::Collection;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{ServerCapabilities, ServerConfig};
use rmcp::service::{Peer, RoleServer};
use rmcp::{ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

const INSTRUCTIONS: &str = "Nexti is a spaced-repetition app (an Anki successor). \
These tools work on the user's local collection. Call list_decks and list_note_types \
before adding notes (add_notes creates the deck if it doesn't exist yet), and search_notes to avoid duplicates. Field names are case-sensitive. \
Use preview_card to check how a note renders. add_notes and update_note do not change the \
collection directly: they create a proposal the user reviews and accepts in Nexti, unless \
they turned on Auto mode for you. Tell the user when proposals are waiting. \
When the user is writing a note in Nexti's Add screen, work on that note with them: read it \
with get_editor_note and propose changes with suggest_editor_edit (they appear on the fields \
for the user to accept); don't call add_notes for the note they are writing. Cloze notes use \
{{c1::answer}} or {{c1::answer::hint}}; math is \\(inline\\) or \\[display\\] LaTeX.";

#[derive(Clone)]
pub struct NextiMcp {
    collection: PathBuf,
    agent_name: Option<String>,
    via: AgentChannel,
    tool_router: ToolRouter<Self>,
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
pub struct CardIdArgs {
    /// A card id (from search with cards, or a review session).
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
pub struct PreviewArgs {
    pub note_type: String,
    pub fields: BTreeMap<String, String>,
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

#[tool_router]
impl NextiMcp {
    pub fn new(collection: PathBuf, agent_name: Option<String>, via: AgentChannel) -> Self {
        Self {
            collection,
            agent_name,
            via,
            tool_router: Self::tool_router(),
        }
    }

    fn open(&self) -> Result<Collection, String> {
        Collection::open(&self.collection)
            .map_err(|e| format!("could not open the collection: {e}"))
    }

    fn actor(&self, client: &Peer<RoleServer>) -> Actor {
        if let Some(name) = &self.agent_name {
            return Actor::Agent {
                name: name.clone(),
                via: self.via,
            };
        }
        let name = client
            .peer_info()
            .map(|i| {
                i.client_info
                    .title
                    .clone()
                    .unwrap_or(i.client_info.name.clone())
            })
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "MCP agent".into());
        Actor::Agent {
            name,
            via: self.via,
        }
    }

    #[tool(description = "List decks with today's due counts (new, learning, review).")]
    async fn list_decks(&self) -> Result<String, String> {
        let mut col = self.open()?;
        let decks = col.deck_list(OffsetDateTime::now_utc()).map_err(err)?;
        json(
            &decks
                .into_iter()
                .map(|d| DeckOut {
                    name: d.name,
                    new: d.counts.new,
                    learning: d.counts.learning,
                    review: d.counts.review,
                })
                .collect::<Vec<_>>(),
        )
    }

    #[tool(description = "List note types with their field names and card templates.")]
    async fn list_note_types(&self) -> Result<String, String> {
        let col = self.open()?;
        let out: Vec<_> = col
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
            .collect();
        json(&out)
    }

    #[tool(
        description = "Search notes. Returns ids, note type, decks, fields and tags. To check for duplicates, search for the key words of each new card rather than listing a whole deck; to learn a deck's style, a limit of 5 to 10 is plenty."
    )]
    async fn search_notes(&self, Parameters(a): Parameters<SearchArgs>) -> Result<String, String> {
        let col = self.open()?;
        // Compact JSON: results can be long, and agents read them whole.
        let notes = col
            .search_notes(&a.query, a.limit.unwrap_or(50))
            .map_err(err)?;
        serde_json::to_string(&notes).map_err(err)
    }

    #[tool(description = "The full search syntax accepted by search_notes.")]
    async fn search_syntax(&self) -> String {
        nexti_core::search::SYNTAX_HELP.to_owned()
    }

    #[tool(
        description = "Study statistics: true retention over the last 30 days, retention targets, cards by state, today's reviews and a 30-day due forecast."
    )]
    async fn stats(&self) -> Result<String, String> {
        let col = self.open()?;
        json(&col.stats(OffsetDateTime::now_utc()).map_err(err)?)
    }

    #[tool(
        description = "Explain in plain language why a card is due when it is (FSRS stability, retention target, recall chance now)."
    )]
    async fn why_due(&self, Parameters(a): Parameters<CardIdArgs>) -> Result<String, String> {
        let col = self.open()?;
        col.why_due(
            nexti_core::CardId(parse_id(&a.card_id)?),
            OffsetDateTime::now_utc(),
        )
        .map_err(err)
    }

    #[tool(description = "Get one note by id.")]
    async fn get_note(&self, Parameters(a): Parameters<NoteIdArgs>) -> Result<String, String> {
        let col = self.open()?;
        json(&col.note(NoteId(parse_id(&a.id)?)).map_err(err)?)
    }

    #[tool(
        description = "Add notes to a deck. If the deck doesn't exist yet it is created too (with any missing parents), in the same proposal. Creates one proposal for all of them, which the user accepts in Nexti (applied at once if they enabled Auto mode for you). Returns the change id and status. Several proposals may target the same new deck; it is created once."
    )]
    async fn add_notes(
        &self,
        Parameters(a): Parameters<AddNotesArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, String> {
        if a.notes.is_empty() {
            return Err("notes is empty".into());
        }
        let mut col = self.open()?;
        let notes = a.notes.into_iter().map(|n| (n.fields, n.tags)).collect();
        let ops = col
            .add_notes_ops(&a.deck, &a.note_type, notes)
            .map_err(err)?;
        self.submit(&mut col, &client, ops, a.dry_run, a.idempotency_key)
    }

    #[tool(
        description = "Create a deck by its full name, e.g. \"Spanish::Restaurant\" (missing parent decks are created too). Creates a proposal the user accepts. You don't need this before add_notes: add_notes proposes a missing deck itself."
    )]
    async fn create_deck(
        &self,
        Parameters(a): Parameters<CreateDeckArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, String> {
        let mut col = self.open()?;
        let ops = col.create_deck_ops(&a.name).map_err(err)?;
        self.submit(&mut col, &client, ops, false, None)
    }

    #[tool(
        description = "Change a note's fields and/or tags. Creates a proposal the user accepts (or applies at once in Auto mode)."
    )]
    async fn update_note(
        &self,
        Parameters(a): Parameters<UpdateNoteArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, String> {
        let mut col = self.open()?;
        let id = NoteId(parse_id(&a.id)?);
        let note = col.note(id).map_err(err)?;
        let mut ops = Vec::new();
        if !a.fields.is_empty() {
            if let Some(k) = a.fields.keys().find(|k| !note.fields.contains_key(*k)) {
                let names: Vec<_> = note.fields.keys().collect();
                return Err(format!(
                    "this note has no field {k:?}; its fields are {names:?}"
                ));
            }
            let note_type = col
                .store()
                .note_types()
                .map_err(err)?
                .into_iter()
                .find(|n| n.name == note.note_type)
                .ok_or("note type not found")?;
            let fields = note_type
                .fields
                .iter()
                .map(|f| {
                    a.fields
                        .get(&f.name)
                        .or(note.fields.get(&f.name))
                        .cloned()
                        .unwrap_or_default()
                })
                .collect();
            ops.push(Op::UpdateNoteFields { note: id, fields });
        }
        if let Some(tags) = a.tags {
            ops.push(Op::SetTags { note: id, tags });
        }
        if ops.is_empty() {
            return Err("nothing to change: give fields and/or tags".into());
        }
        self.submit(&mut col, &client, ops, false, None)
    }

    #[tool(
        description = "Render how a note would look as cards (question and answer HTML), without saving anything."
    )]
    async fn preview_card(&self, Parameters(a): Parameters<PreviewArgs>) -> Result<String, String> {
        let col = self.open()?;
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
        client: Peer<RoleServer>,
    ) -> Result<String, String> {
        let mut col = self.open()?;
        if let Some(nt) = col.occlusion_note_type().map_err(err)? {
            return Err(format!("the collection already has one: {:?}", nt.name));
        }
        let ops = vec![Op::CreateNoteType {
            note_type: nexti_core::occlusion::stock_note_type(),
        }];
        self.submit(&mut col, &client, ops, false, None)
    }

    #[tool(
        description = "Check whether a proposed change was accepted, rejected or is still pending."
    )]
    async fn get_change(&self, Parameters(a): Parameters<ChangeArgs>) -> Result<String, String> {
        let col = self.open()?;
        let status = col
            .change_status(ChangeId(parse_id(&a.change_id)?))
            .map_err(err)?
            .ok_or("no change with that id")?;
        json(&serde_json::json!({ "change_id": a.change_id, "status": status }))
    }

    #[tool(
        description = "Read the note the user is writing in Nexti's Add screen: note type, deck, fields in order, tags, how many cards it would make, likely duplicates, and your suggestions still waiting for the user. Returns open: false when no note is open."
    )]
    async fn get_editor_note(&self) -> Result<String, String> {
        let col = self.open()?;
        let Some(v) = col.draft_view().map_err(err)? else {
            return json(&serde_json::json!({
                "open": false,
                "next": "The user has no note open. Use add_notes to propose new notes instead."
            }));
        };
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
        client: Peer<RoleServer>,
    ) -> Result<String, String> {
        if a.fields.is_empty() && a.tags.is_none() {
            return Err("nothing to suggest: give fields and/or tags".into());
        }
        let mut col = self.open()?;
        let out = col
            .suggest_draft(self.actor(&client), a.fields, a.tags, a.reason)
            .map_err(err)?;
        let next = if out.status == "applied" {
            "Written into the note (Auto mode is on for you)."
        } else {
            "Shown on the note; the user accepts or dismisses it."
        };
        json(&serde_json::json!({ "status": out.status, "next": next }))
    }

    #[tool(
        description = "The change log, newest first: what changed, who changed it (the user, an agent, a token), its status and whether it can be undone."
    )]
    async fn history(&self, Parameters(a): Parameters<HistoryArgs>) -> Result<String, String> {
        let col = self.open()?;
        json(&col.history(a.limit.unwrap_or(20)).map_err(err)?)
    }

    #[tool(
        description = "Undo applied changes by id (from history). Refused if a later change touched the same notes or cards; include that one too. Creates a proposal the user accepts (or applies at once in Auto mode)."
    )]
    async fn undo_changes(
        &self,
        Parameters(a): Parameters<UndoArgs>,
        client: Peer<RoleServer>,
    ) -> Result<String, String> {
        let mut col = self.open()?;
        let ids = a
            .change_ids
            .iter()
            .map(|s| parse_id(s).map(ChangeId))
            .collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Err("give at least one change id".into());
        }
        let set = col
            .undo_change_set(&ids, self.actor(&client))
            .map_err(err)?;
        self.submit(&mut col, &client, set.ops, false, None)
    }

    #[tool(description = "List changes waiting for the user's review, from any agent.")]
    async fn list_proposals(&self) -> Result<String, String> {
        let col = self.open()?;
        let out: Vec<_> = col
            .proposals()
            .map_err(err)?
            .into_iter()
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
}

impl NextiMcp {
    fn submit(
        &self,
        col: &mut Collection,
        client: &Peer<RoleServer>,
        ops: Vec<Op>,
        dry_run: bool,
        idempotency_key: Option<String>,
    ) -> Result<String, String> {
        let change = ChangeSet {
            id: ChangeId::new(),
            actor: self.actor(client),
            ops,
            idempotency_key,
        };
        let mode = if dry_run {
            WriteMode::DryRun
        } else {
            WriteMode::Apply
        };
        let out = col
            .submit(change, mode, OffsetDateTime::now_utc())
            .map_err(err)?;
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
}

pub fn actor_name(actor: &Actor) -> String {
    match actor {
        Actor::User => "you".into(),
        Actor::Agent { name, .. } => name.clone(),
        Actor::Token { token_id } => format!("token {token_id}"),
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for NextiMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(INSTRUCTIONS)
    }
}

pub fn serve(
    collection: PathBuf,
    agent_name: Option<String>,
    via: AgentChannel,
) -> anyhow::Result<()> {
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
