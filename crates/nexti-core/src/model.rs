//! Domain types. Kept close to Anki's learning model so imports are lossless.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);
        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

id_type!(DeckId);
id_type!(NoteTypeId);
id_type!(NoteId);
id_type!(CardId);
id_type!(ChangeId);

id_type!(DeckConfigId);
id_type!(ReviewId);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deck {
    pub id: DeckId,
    /// Full path, using `::` as the separator like Anki ("Japanese::Vocab").
    pub name: String,
    /// HTML shown on the deck overview.
    #[serde(default)]
    pub description: String,
    /// Study options preset; `None` uses the collection default.
    #[serde(default)]
    pub config: Option<DeckConfigId>,
}

/// A study options preset shared by decks (Anki's "deck options").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeckConfig {
    pub id: DeckConfigId,
    pub name: String,
    pub new_per_day: u32,
    pub reviews_per_day: u32,
    /// Learning and relearning steps, in minutes.
    pub learn_steps_mins: Vec<f32>,
    pub relearn_steps_mins: Vec<f32>,
    pub desired_retention: f32,
    /// FSRS parameters (FSRS-6: 21 values). Empty means use the defaults.
    pub fsrs_params: Vec<f32>,
    pub max_interval_days: u32,
    pub bury_new_siblings: bool,
    pub bury_review_siblings: bool,
    pub bury_interday_learning_siblings: bool,
    pub leech_threshold: u32,
    /// Suspend a card when it becomes a leech (otherwise only tag it).
    pub leech_suspend: bool,
    /// Play a side's audio, video and speech when it appears (Anki's
    /// "Don't play audio automatically", inverted).
    #[serde(default = "yes")]
    pub autoplay_audio: bool,
    /// Replaying on the answer side also replays the question's audio (Anki's
    /// "Skip question when replaying answer", inverted).
    #[serde(default = "yes")]
    pub replay_question_audio: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteType {
    pub id: NoteTypeId,
    pub name: String,
    pub kind: NoteTypeKind,
    pub fields: Vec<FieldDef>,
    pub templates: Vec<CardTemplate>,
    pub css: String,
    /// Index of the field shown in the browser's sort column.
    #[serde(default)]
    pub sort_field: u32,
    #[serde(default)]
    pub latex: LatexConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteTypeKind {
    Standard,
    Cloze,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Editor presentation, kept for faithful round trips.
    #[serde(default)]
    pub font: String,
    #[serde(default)]
    pub font_size: u32,
    #[serde(default)]
    pub rtl: bool,
    #[serde(default)]
    pub sticky: bool,
    #[serde(default)]
    pub plain_text: bool,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub exclude_from_search: bool,
}

impl FieldDef {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            font: String::new(),
            font_size: 0,
            rtl: false,
            sticky: false,
            plain_text: false,
            collapsed: false,
            exclude_from_search: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CardTemplate {
    pub name: String,
    pub front: String,
    pub back: String,
    /// Optional simplified templates for the browser's columns.
    #[serde(default)]
    pub browser_front: String,
    #[serde(default)]
    pub browser_back: String,
    /// Deck new cards from this template go to, overriding the note's deck.
    #[serde(default)]
    pub target_deck: Option<DeckId>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LatexConfig {
    pub preamble: String,
    pub postamble: String,
    pub svg: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: NoteId,
    /// Globally unique id, stable across collections (Anki's note guid), used
    /// to recognise the same note when a deck is imported again.
    pub guid: String,
    pub note_type: NoteTypeId,
    pub fields: Vec<String>,
    pub tags: Vec<String>,
    pub modified: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: CardId,
    pub note: NoteId,
    pub deck: DeckId,
    /// Template index (or cloze number minus one).
    pub ordinal: u16,
    pub state: CardState,
    pub queue: Queue,
    /// When the card is next due. `None` for new cards, which are ordered by
    /// `new_position` instead.
    pub due: Option<OffsetDateTime>,
    pub new_position: Option<u32>,
    /// Current interval in days (review cards).
    pub interval_days: u32,
    /// SM-2 ease factor (2.5 = 250%). Unused by FSRS; kept so exports back to
    /// Anki do not lose it.
    pub ease_factor: f32,
    pub reps: u32,
    pub lapses: u32,
    /// Learning steps left today, as Anki stores it.
    pub remaining_steps: u32,
    pub memory: Option<MemoryState>,
    /// Per-card desired retention when it differs from the preset's.
    pub desired_retention: Option<f32>,
    pub last_review: Option<OffsetDateTime>,
    pub flags: u8,
}

/// Where a card is in its learning life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardState {
    New,
    Learning,
    Review,
    Relearning,
}

/// Whether a card is shown in study. Independent of [`CardState`], so a
/// suspended review card stays a review card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Queue {
    Active,
    Suspended,
    /// Buried automatically because a sibling was studied today.
    BuriedSibling,
    /// Buried by hand.
    BuriedManual,
}

/// FSRS memory state for one card.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MemoryState {
    pub stability: f32,
    pub difficulty: f32,
    /// FSRS-7 fast stability trace; equals `stability` under FSRS-6.
    pub stability_fast: f32,
}

/// One entry in the append-only review log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub id: ReviewId,
    pub card: CardId,
    pub reviewed_at: OffsetDateTime,
    /// `None` for log entries that are not answers (manual reschedules).
    pub rating: Option<Rating>,
    pub kind: ReviewKind,
    /// Interval after this review, in days (fractions for learning steps).
    pub interval_days: f32,
    pub last_interval_days: f32,
    /// SM-2 ease factor at the time, or FSRS difficulty as Anki logs it.
    pub ease_factor: f32,
    /// How long the answer took, in milliseconds.
    pub taken_ms: u32,
    pub memory: Option<MemoryState>,
    pub actor: Actor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    Learn,
    Review,
    Relearn,
    /// Studied in a filtered deck ahead of schedule (Anki "cram").
    Filtered,
    /// Due date set or reset by hand.
    Manual,
    /// Rescheduled in bulk, e.g. after FSRS parameters changed.
    Rescheduled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rating {
    Again = 1,
    Hard = 2,
    Good = 3,
    Easy = 4,
}

impl Rating {
    /// From the 1-4 button number Anki and FSRS use.
    pub fn from_number(n: u8) -> Option<Self> {
        match n {
            1 => Some(Self::Again),
            2 => Some(Self::Hard),
            3 => Some(Self::Good),
            4 => Some(Self::Easy),
            _ => None,
        }
    }
}

/// Who made a change. Every write records one, so history and undo work
/// across humans, pairing agents and API tokens alike.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Actor {
    User,
    Agent { name: String, via: AgentChannel },
    Token { token_id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentChannel {
    Acp,
    Mcp,
    Api,
}
