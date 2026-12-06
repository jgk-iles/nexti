//! The fidelity report (M1.5): what an import found, what it brought in, and
//! everything it left out or changed, with reasons. Nothing is dropped
//! silently: every skip and every adjustment lands here.

use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;

use crate::package::CollectionFormat;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Tally {
    /// In the package.
    pub found: usize,
    /// Written to the collection.
    pub imported: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub decks: Tally,
    pub deck_configs: Tally,
    pub note_types: Tally,
    pub notes: Tally,
    pub cards: Tally,
    pub reviews: Tally,
    pub media: Tally,
}

/// A group of items handled the same way, e.g. "3 cards skipped because ...".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// Kind of item: "deck", "note", "card", "review", "media", ...
    pub item: String,
    pub reason: String,
    pub count: usize,
    /// Up to five examples (names or Anki ids) to help find them.
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportReport {
    pub source: String,
    pub format: CollectionFormat,
    pub anki_schema: u32,
    pub dry_run: bool,
    pub counts: Counts,
    /// Items not imported.
    pub skipped: Vec<Issue>,
    /// Items imported with a change worth knowing about.
    pub adjusted: Vec<Issue>,
}

impl ImportReport {
    /// True when everything in the package came across unchanged.
    pub fn is_lossless(&self) -> bool {
        self.skipped.is_empty() && self.adjusted.is_empty()
    }
}

const MAX_EXAMPLES: usize = 5;

/// Collects issues, grouping them by (item, reason).
#[derive(Debug, Default)]
pub(crate) struct Issues {
    groups: BTreeMap<(String, String), (usize, Vec<String>)>,
}

impl Issues {
    pub fn add(&mut self, item: &str, reason: impl Into<String>, example: impl fmt::Display) {
        self.add_n(item, reason, 1, Some(example.to_string()));
    }

    pub fn add_n(
        &mut self,
        item: &str,
        reason: impl Into<String>,
        count: usize,
        example: Option<String>,
    ) {
        if count == 0 {
            return;
        }
        let entry = self
            .groups
            .entry((item.to_owned(), reason.into()))
            .or_default();
        entry.0 += count;
        if let Some(e) = example
            && entry.1.len() < MAX_EXAMPLES
        {
            entry.1.push(e);
        }
    }

    pub fn into_vec(self) -> Vec<Issue> {
        self.groups
            .into_iter()
            .map(|((item, reason), (count, examples))| Issue {
                item,
                reason,
                count,
                examples,
            })
            .collect()
    }
}

impl fmt::Display for ImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verb = if self.dry_run {
            "Dry run (nothing written)"
        } else {
            "Imported"
        };
        writeln!(
            f,
            "{verb}: {} ({}, Anki schema {})",
            self.source,
            self.format.file_name(),
            self.anki_schema
        )?;
        writeln!(f)?;
        writeln!(f, "  {:<14} {:>9} {:>9}", "", "found", "imported")?;
        let c = &self.counts;
        for (name, t) in [
            ("decks", &c.decks),
            ("deck options", &c.deck_configs),
            ("note types", &c.note_types),
            ("notes", &c.notes),
            ("cards", &c.cards),
            ("reviews", &c.reviews),
            ("media files", &c.media),
        ] {
            writeln!(f, "  {name:<14} {:>9} {:>9}", t.found, t.imported)?;
        }
        for (title, issues) in [("Skipped", &self.skipped), ("Adjusted", &self.adjusted)] {
            if issues.is_empty() {
                continue;
            }
            writeln!(f)?;
            writeln!(f, "{title}:")?;
            for i in issues {
                let plural = if i.count == 1 { "" } else { "s" };
                write!(f, "  - {} {}{plural}: {}", i.count, i.item, i.reason)?;
                if !i.examples.is_empty() {
                    write!(f, " (e.g. {})", i.examples.join(", "))?;
                }
                writeln!(f)?;
            }
        }
        if self.is_lossless() {
            writeln!(f)?;
            writeln!(f, "Nothing was skipped or changed.")?;
        }
        Ok(())
    }
}
