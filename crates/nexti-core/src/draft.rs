//! The note being written in an editor, shared with a pairing agent.
//!
//! A draft is scratch state, not collection content: nothing in it is
//! studied, synced or undone. It exists so that the user and their agent can
//! work on the same unsaved note at once. The note only enters the collection
//! when the user adds it, as an ordinary `AddNote` (or `UpdateNoteFields`)
//! change with an [`Actor`].
//!
//! Agents don't overwrite what the user is typing. Their edits arrive as
//! [`DraftSuggestion`]s that the user accepts or dismisses field by field,
//! the same "propose by default" rule as every other agent write
//! (`ops::effective_mode`); with Auto mode on they are written straight in.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{Actor, NoteId};

/// A note in progress, by names (as forms and agents supply them).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Note type name, e.g. "Basic".
    pub note_type: String,
    /// Full deck name, e.g. "Science::Physics".
    pub deck: String,
    /// Field values (HTML) by field name.
    pub fields: BTreeMap<String, String>,
    pub tags: Vec<String>,
    /// The note being edited, or `None` when adding a new one.
    #[serde(default)]
    pub editing: Option<NoteId>,
    /// Bumped on every save, so each side can tell the other changed it.
    #[serde(default)]
    pub revision: u64,
}

impl Draft {
    /// True when no field has any text in it.
    pub fn is_blank(&self) -> bool {
        self.fields.values().all(|v| v.trim().is_empty())
    }
}

/// An agent's proposed change to the draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSuggestion {
    pub id: Uuid,
    pub actor: Actor,
    /// New values for these fields; fields left out are untouched.
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// If set, replaces the draft's tags.
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// The agent's one-line reason, shown beside the suggestion.
    #[serde(default)]
    pub comment: String,
}

impl DraftSuggestion {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.tags.is_none()
    }
}

/// Which parts of a suggestion to accept or dismiss.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestionPart {
    /// Field names; empty with `tags` false means the whole suggestion.
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub tags: bool,
}

impl SuggestionPart {
    pub fn all() -> Self {
        Self::default()
    }

    fn is_all(&self) -> bool {
        self.fields.is_empty() && !self.tags
    }
}

/// Write the chosen parts of a suggestion into the draft (when `accept`),
/// and remove them from the suggestion either way. Returns what is left of
/// the suggestion, or `None` once nothing is.
pub fn resolve(
    draft: &mut Draft,
    mut suggestion: DraftSuggestion,
    part: &SuggestionPart,
    accept: bool,
) -> Option<DraftSuggestion> {
    let fields: Vec<String> = if part.is_all() {
        suggestion.fields.keys().cloned().collect()
    } else {
        part.fields.clone()
    };
    for name in fields {
        if let Some(value) = suggestion.fields.remove(&name)
            && accept
        {
            draft.fields.insert(name, value);
        }
    }
    if (part.is_all() || part.tags)
        && let Some(tags) = suggestion.tags.take()
        && accept
    {
        draft.tags = tags;
    }
    (!suggestion.is_empty()).then_some(suggestion)
}

/// Normalise tags as typed: split on whitespace, drop empties and repeats.
pub fn clean_tags<I, S>(tags: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        for part in t.as_ref().split_whitespace() {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(part)) {
                out.push(part.to_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentChannel;

    fn draft() -> Draft {
        Draft {
            note_type: "Basic".into(),
            deck: "Physics".into(),
            fields: [("Front", "Escape velocity?"), ("Back", "11 km/s")]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            tags: vec!["physics".into()],
            editing: None,
            revision: 3,
        }
    }

    fn suggestion() -> DraftSuggestion {
        DraftSuggestion {
            id: Uuid::nil(),
            actor: Actor::Agent {
                name: "Claude".into(),
                via: AgentChannel::Acp,
            },
            fields: [("Front", "Earth's escape velocity?"), ("Back", "11.2 km/s")]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            tags: Some(vec!["physics".into(), "gravity".into()]),
            comment: "More precise".into(),
        }
    }

    #[test]
    fn accepting_one_field_leaves_the_rest_pending() {
        let mut d = draft();
        let part = SuggestionPart {
            fields: vec!["Back".into()],
            tags: false,
        };
        let left = resolve(&mut d, suggestion(), &part, true).unwrap();
        assert_eq!(d.fields["Back"], "11.2 km/s");
        assert_eq!(d.fields["Front"], "Escape velocity?");
        assert_eq!(left.fields.keys().collect::<Vec<_>>(), ["Front"]);
        assert!(left.tags.is_some());
    }

    #[test]
    fn dismissing_everything_changes_nothing() {
        let mut d = draft();
        assert!(resolve(&mut d, suggestion(), &SuggestionPart::all(), false).is_none());
        assert_eq!(d, draft());
    }

    #[test]
    fn accepting_everything_applies_fields_and_tags() {
        let mut d = draft();
        assert!(resolve(&mut d, suggestion(), &SuggestionPart::all(), true).is_none());
        assert_eq!(d.fields["Front"], "Earth's escape velocity?");
        assert_eq!(d.tags, ["physics", "gravity"]);
    }

    #[test]
    fn tags_are_split_and_deduplicated() {
        assert_eq!(
            clean_tags(["physics  orbits", "Physics", "", "a::b"]),
            ["physics", "orbits", "a::b"]
        );
    }
}
