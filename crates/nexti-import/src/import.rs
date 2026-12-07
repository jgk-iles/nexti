//! Mapping an Anki collection into a Nexti collection (M1.2–M1.4).
//!
//! The whole import is one transaction: either everything in the report is
//! written, or nothing is. It is recorded as one [`ChangeSet`] with an
//! [`Op::Import`] summary, so history shows it as a single entry.
//!
//! Re-importing is safe: notes are matched by guid and left alone if already
//! present (with their cards and reviews), decks are matched by name, and note
//! types and presets by the Anki id they were imported from.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use nexti_core::ops::{ChangeSet, ImportSummary, Op};
use nexti_core::*;
use nexti_store::{ChangeStatus, MediaFile, Store, Tx};
use sha1::{Digest, Sha1};
use time::OffsetDateTime;
use uuid::{NoContext, Timestamp, Uuid};

use crate::anki::{self, AnkiCard, AnkiCollection, AnkiNotetype, AnkiRevlog};
use crate::media;
use crate::package::Package;
use crate::report::{Counts, ImportReport, Issues};

const SOURCE: &str = "anki";
const DEFAULT_DECK_ID: i64 = 1;
const DAY_SECS: i64 = 86_400;
/// Anki due values above this are timestamps (seconds), below it day numbers.
const TIMESTAMP_THRESHOLD: i64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, Default)]
pub struct ImportOptions {
    /// Build the full report but write nothing.
    pub dry_run: bool,
}

/// Import an `.apkg`/`.colpkg` into `store`, writing media files to `media_dir`.
pub fn import_package(
    path: &Path,
    store: &mut Store,
    media_dir: &Path,
    options: ImportOptions,
) -> Result<ImportReport> {
    let mut package = Package::open(path)?;
    let collection = anki::read_collection(package.collection_path())?;
    let source = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());

    let tx = store.begin()?;
    let mut importer = Importer {
        tx: &tx,
        col: &collection,
        counts: Counts::default(),
        skipped: Issues::default(),
        adjusted: Issues::default(),
        decks: HashMap::new(),
        deck_configs: HashMap::new(),
        notetypes: HashMap::new(),
        notes: HashMap::new(),
        cards: HashMap::new(),
        media_renames: HashMap::new(),
    };
    importer.deck_configs()?;
    importer.decks()?;
    importer.notetypes()?;
    importer.media(&mut package, media_dir, options.dry_run)?;
    importer.notes()?;
    importer.cards()?;
    importer.reviews()?;

    let report = ImportReport {
        source: source.clone(),
        format: package.format,
        anki_schema: collection.schema,
        dry_run: options.dry_run,
        counts: importer.counts.clone(),
        skipped: std::mem::take(&mut importer.skipped).into_vec(),
        adjusted: std::mem::take(&mut importer.adjusted).into_vec(),
    };

    let c = &report.counts;
    let change = ChangeSet {
        id: ChangeId::new(),
        actor: Actor::User,
        ops: vec![Op::Import(ImportSummary {
            source: format!("{SOURCE}:{source}"),
            decks: c.decks.imported as u32,
            note_types: c.note_types.imported as u32,
            notes: c.notes.imported as u32,
            cards: c.cards.imported as u32,
            reviews: c.reviews.imported as u32,
            media: c.media.imported as u32,
        })],
        idempotency_key: None,
    };
    tx.record_change(&change, ChangeStatus::Applied)?;
    if !options.dry_run {
        tx.commit()?;
    }
    Ok(report)
}

struct Importer<'a, 't> {
    tx: &'a Tx<'t>,
    col: &'a AnkiCollection,
    counts: Counts,
    skipped: Issues,
    adjusted: Issues,
    decks: HashMap<i64, DeckId>,
    deck_configs: HashMap<i64, DeckConfigId>,
    /// Anki note type id → (Nexti id, field count, template count, cloze).
    notetypes: HashMap<i64, (NoteTypeId, usize, usize, bool)>,
    notes: HashMap<i64, NoteId>,
    cards: HashMap<i64, CardId>,
    media_renames: HashMap<String, String>,
}

impl Importer<'_, '_> {
    fn deck_configs(&mut self) -> Result<()> {
        let used: HashSet<i64> = self
            .col
            .decks
            .iter()
            .filter(|d| !d.filtered)
            .filter_map(|d| d.config_id)
            .collect();
        for c in &self.col.deck_configs {
            self.counts.deck_configs.found += 1;
            if !used.contains(&c.id) {
                self.skipped
                    .add("deck options preset", "not used by any deck", &c.name);
                continue;
            }
            if let Some(id) = self.mapped(Kind::DeckConfig, c.id)? {
                self.deck_configs.insert(c.id, DeckConfigId(id));
                self.adjusted.add(
                    "deck options preset",
                    "already imported earlier; kept the existing one",
                    &c.name,
                );
                continue;
            }
            if c.fsrs_version != 0 && c.fsrs_version < 6 {
                self.adjusted.add(
                    "deck options preset",
                    format!(
                        "has FSRS-{} parameters only; kept as-is, re-optimise for FSRS-6",
                        c.fsrs_version
                    ),
                    &c.name,
                );
            }
            let config = DeckConfig {
                id: DeckConfigId::new(),
                name: c.name.clone(),
                new_per_day: c.new_per_day,
                reviews_per_day: c.reviews_per_day,
                learn_steps_mins: c.learn_steps.clone(),
                relearn_steps_mins: c.relearn_steps.clone(),
                desired_retention: c.desired_retention,
                fsrs_params: c.fsrs_params.clone(),
                max_interval_days: c.max_interval,
                bury_new_siblings: c.bury_new,
                bury_review_siblings: c.bury_reviews,
                bury_interday_learning_siblings: c.bury_interday,
                leech_threshold: c.leech_threshold,
                leech_suspend: c.leech_suspend,
                autoplay_audio: c.autoplay_audio,
                replay_question_audio: c.replay_question_audio,
            };
            self.tx.insert_deck_config(&config)?;
            self.map(Kind::DeckConfig, c.id, config.id.0)?;
            self.deck_configs.insert(c.id, config.id);
            self.counts.deck_configs.imported += 1;
        }
        Ok(())
    }

    fn decks(&mut self) -> Result<()> {
        let existing: HashMap<String, DeckId> = self
            .tx
            .decks()?
            .into_iter()
            .map(|d| (d.name, d.id))
            .collect();
        let known: HashSet<i64> = self.col.decks.iter().map(|d| d.id).collect();
        let default_used = self
            .col
            .cards
            .iter()
            .any(|c| home_deck(c) == DEFAULT_DECK_ID || !known.contains(&home_deck(c)));

        for d in &self.col.decks {
            self.counts.decks.found += 1;
            if d.filtered {
                let n = self
                    .col
                    .cards
                    .iter()
                    .filter(|c| c.deck == d.id && c.original_deck != 0)
                    .count();
                self.skipped.add(
                    "filtered deck",
                    format!(
                        "filtered decks are not supported yet; its cards ({n}) went back to their home decks"
                    ),
                    &d.name,
                );
                continue;
            }
            if d.id == DEFAULT_DECK_ID && !default_used {
                self.skipped
                    .add("deck", "Anki's empty built-in Default deck", &d.name);
                continue;
            }
            if let Some(&id) = existing.get(&d.name) {
                self.decks.insert(d.id, id);
                self.adjusted.add(
                    "deck",
                    "a deck with this name already exists; merged into it",
                    &d.name,
                );
                continue;
            }
            let deck = Deck {
                id: DeckId::new(),
                name: d.name.clone(),
                description: d.description.clone(),
                config: d.config_id.and_then(|c| self.deck_configs.get(&c).copied()),
            };
            if d.config_id.is_some() && deck.config.is_none() {
                self.adjusted.add(
                    "deck",
                    "its options preset is missing from the package; uses the defaults",
                    &d.name,
                );
            }
            self.tx.insert_deck(&deck)?;
            self.map(Kind::Deck, d.id, deck.id.0)?;
            self.decks.insert(d.id, deck.id);
            self.counts.decks.imported += 1;
        }

        // Cards whose deck is gone (Anki tolerates this) land in Default.
        if default_used && !self.decks.contains_key(&DEFAULT_DECK_ID) {
            let deck = Deck {
                id: DeckId::new(),
                name: "Default".into(),
                description: String::new(),
                config: None,
            };
            if let Some(&id) = existing.get("Default") {
                self.decks.insert(DEFAULT_DECK_ID, id);
            } else {
                self.tx.insert_deck(&deck)?;
                self.decks.insert(DEFAULT_DECK_ID, deck.id);
                self.counts.decks.imported += 1;
            }
        }
        Ok(())
    }

    fn notetypes(&mut self) -> Result<()> {
        for nt in &self.col.notetypes {
            self.counts.note_types.found += 1;
            if nt.fields.is_empty() || nt.templates.is_empty() {
                self.skipped.add(
                    "note type",
                    "has no fields or no card templates (its notes are skipped too)",
                    &nt.name,
                );
                continue;
            }
            if let Some(id) = self.mapped(Kind::NoteType, nt.id)? {
                self.notetypes.insert(
                    nt.id,
                    (
                        NoteTypeId(id),
                        nt.fields.len(),
                        nt.templates.len(),
                        nt.cloze,
                    ),
                );
                self.adjusted.add(
                    "note type",
                    "already imported earlier; kept the existing one",
                    &nt.name,
                );
                continue;
            }
            let note_type = self.convert_notetype(nt);
            self.tx.insert_note_type(&note_type)?;
            self.map(Kind::NoteType, nt.id, note_type.id.0)?;
            self.notetypes.insert(
                nt.id,
                (note_type.id, nt.fields.len(), nt.templates.len(), nt.cloze),
            );
            self.counts.note_types.imported += 1;
        }
        Ok(())
    }

    fn convert_notetype(&mut self, nt: &AnkiNotetype) -> NoteType {
        let templates = nt
            .templates
            .iter()
            .map(|t| {
                let target_deck = match t.target_deck {
                    0 => None,
                    id => {
                        let mapped = self.decks.get(&id).copied();
                        if mapped.is_none() {
                            self.adjusted.add(
                                "card template",
                                "its deck override points at a deck not in the package; cleared",
                                format!("{} / {}", nt.name, t.name),
                            );
                        }
                        mapped
                    }
                };
                CardTemplate {
                    name: t.name.clone(),
                    front: media::rewrite(&t.front, &self.media_renames),
                    back: media::rewrite(&t.back, &self.media_renames),
                    browser_front: t.browser_front.clone(),
                    browser_back: t.browser_back.clone(),
                    target_deck,
                }
            })
            .collect();
        NoteType {
            id: NoteTypeId::new(),
            name: nt.name.clone(),
            kind: if nt.cloze {
                NoteTypeKind::Cloze
            } else {
                NoteTypeKind::Standard
            },
            fields: nt
                .fields
                .iter()
                .map(|f| FieldDef {
                    name: f.name.clone(),
                    description: f.description.clone(),
                    font: f.font.clone(),
                    font_size: f.font_size,
                    rtl: f.rtl,
                    sticky: f.sticky,
                    plain_text: f.plain_text,
                    collapsed: f.collapsed,
                    exclude_from_search: f.exclude_from_search,
                })
                .collect(),
            templates,
            css: media::rewrite(&nt.css, &self.media_renames),
            sort_field: nt.sort_field,
            latex: LatexConfig {
                preamble: nt.latex_pre.clone(),
                postamble: nt.latex_post.clone(),
                svg: nt.latex_svg,
            },
        }
    }

    fn media(&mut self, package: &mut Package, media_dir: &Path, dry_run: bool) -> Result<()> {
        if !dry_run && !package.media.is_empty() {
            std::fs::create_dir_all(media_dir)
                .with_context(|| format!("creating {}", media_dir.display()))?;
        }
        let mut taken: HashSet<String> = HashSet::new();
        for entry in package.media.clone() {
            self.counts.media.found += 1;
            let bytes = match package.read_media(&entry) {
                Ok(b) => b,
                Err(e) => {
                    self.skipped.add(
                        "media file",
                        format!("could not be read: {e:#}"),
                        &entry.name,
                    );
                    continue;
                }
            };
            let digest: [u8; 20] = Sha1::digest(&bytes).into();
            if entry.size.is_some_and(|s| s as usize != bytes.len())
                || entry.sha1.is_some_and(|s| s != digest)
            {
                self.skipped.add(
                    "media file",
                    "content does not match the package's checksum",
                    &entry.name,
                );
                continue;
            }
            let sha1 = hex::encode(digest);

            let mut name = media::safe_name(&entry.name);
            if name != entry.name {
                self.adjusted.add(
                    "media file",
                    "renamed to be safe on every OS; references updated",
                    format!("{} → {name}", entry.name),
                );
            }
            match self.tx.media_sha1(&name)? {
                Some(existing) if existing == sha1 => {
                    // Same file already in the collection.
                    self.note_rename(&entry.name, &name);
                    self.counts.media.imported += 1;
                    continue;
                }
                Some(_) => {
                    let new = media::disambiguate(&name, &sha1);
                    self.adjusted.add(
                        "media file",
                        "a different file with this name exists; renamed, references updated",
                        format!("{name} → {new}"),
                    );
                    name = new;
                }
                None if taken.contains(&name) => {
                    // Two package names that sanitise to the same thing.
                    name = media::disambiguate(&name, &sha1);
                }
                None => {}
            }
            if self.tx.media_sha1(&name)?.is_none() {
                if !dry_run {
                    std::fs::write(media_dir.join(&name), &bytes)
                        .with_context(|| format!("writing media file {name}"))?;
                }
                self.tx.insert_media(&MediaFile {
                    name: name.clone(),
                    sha1,
                    size: bytes.len() as i64,
                })?;
            }
            taken.insert(name.clone());
            self.note_rename(&entry.name, &name);
            self.counts.media.imported += 1;
        }
        Ok(())
    }

    fn note_rename(&mut self, old: &str, new: &str) {
        if old != new {
            self.media_renames.insert(old.to_owned(), new.to_owned());
        }
    }

    fn notes(&mut self) -> Result<()> {
        // Media names as they are after this import (references in fields are
        // rewritten to these), to flag notes pointing at missing files.
        let available: HashSet<String> = self.tx.media_names()?.into_iter().collect();

        for n in &self.col.notes {
            self.counts.notes.found += 1;
            let Some(&(note_type, field_count, _, _)) = self.notetypes.get(&n.notetype) else {
                self.skipped
                    .add("note", "its note type is missing or was skipped", n.id);
                continue;
            };
            if self.tx.note_id_for_guid(&n.guid)?.is_some() {
                self.skipped.add(
                    "note",
                    "already in the collection (same guid); left unchanged",
                    n.id,
                );
                continue;
            }
            let mut fields: Vec<String> = n
                .fields
                .iter()
                .map(|f| media::rewrite(f, &self.media_renames))
                .collect();
            if fields.len() < field_count {
                fields.resize(field_count, String::new());
            } else if fields.len() > field_count {
                let extra = fields.split_off(field_count);
                if extra.iter().any(|f| !f.is_empty()) {
                    let last = fields.last_mut().expect("note types have fields");
                    for e in extra.iter().filter(|e| !e.is_empty()) {
                        last.push_str("<br>");
                        last.push_str(e);
                    }
                    self.adjusted.add(
                        "note",
                        "had more fields than its note type; extras appended to the last field",
                        n.id,
                    );
                }
            }
            for f in &fields {
                for r in media::references(f) {
                    if !available.contains(&r) && !r.contains("://") {
                        self.adjusted.add(
                            "note",
                            "refers to a media file that is not in the package",
                            format!("{} ({r})", n.id),
                        );
                    }
                }
            }
            let note = Note {
                id: NoteId(uuid_from_millis(n.id)),
                guid: n.guid.clone(),
                note_type,
                fields,
                tags: n.tags.clone(),
                modified: from_secs(n.mtime_secs),
            };
            self.tx.insert_note(&note)?;
            self.map(Kind::Note, n.id, note.id.0)?;
            self.notes.insert(n.id, note.id);
            self.counts.notes.imported += 1;
        }
        Ok(())
    }

    fn cards(&mut self) -> Result<()> {
        let skipped_notes: HashSet<i64> = self
            .col
            .notes
            .iter()
            .map(|n| n.id)
            .filter(|id| !self.notes.contains_key(id))
            .collect();
        let note_types: HashMap<i64, i64> =
            self.col.notes.iter().map(|n| (n.id, n.notetype)).collect();
        let mut last_review: HashMap<i64, i64> = HashMap::new();
        for r in &self.col.revlog {
            if r.ease > 0 {
                let e = last_review.entry(r.card).or_default();
                *e = (*e).max(r.id);
            }
        }

        for c in &self.col.cards {
            self.counts.cards.found += 1;
            let Some(&note) = self.notes.get(&c.note) else {
                let reason = if skipped_notes.contains(&c.note) {
                    "its note was skipped"
                } else {
                    "its note does not exist"
                };
                self.skipped.add("card", reason, c.id);
                continue;
            };
            let note_type = note_types
                .get(&c.note)
                .and_then(|nt| self.notetypes.get(nt))
                .copied();
            if let Some((_, _, templates, cloze)) = note_type
                && !cloze
                && c.ord as usize >= templates
            {
                self.skipped
                    .add("card", "its card template no longer exists", c.id);
                continue;
            }
            let deck = match self.decks.get(&home_deck(c)) {
                Some(&d) => d,
                None => {
                    self.adjusted
                        .add("card", "its deck no longer exists; moved to Default", c.id);
                    self.decks[&DEFAULT_DECK_ID]
                }
            };
            let card = self.convert_card(c, note, deck, last_review.get(&c.id).copied());
            self.tx.insert_card(&card)?;
            self.map(Kind::Card, c.id, card.id.0)?;
            self.cards.insert(c.id, card.id);
            self.counts.cards.imported += 1;
        }
        Ok(())
    }

    fn convert_card(
        &mut self,
        c: &AnkiCard,
        note: NoteId,
        deck: DeckId,
        last_review_ms: Option<i64>,
    ) -> Card {
        let state = match c.ctype {
            0 => CardState::New,
            1 => CardState::Learning,
            2 => CardState::Review,
            3 => CardState::Relearning,
            other => {
                self.adjusted.add(
                    "card",
                    format!("unknown card type {other}; treated as new"),
                    c.id,
                );
                CardState::New
            }
        };
        let queue = match c.queue {
            -1 => Queue::Suspended,
            -2 => Queue::BuriedSibling,
            -3 => Queue::BuriedManual,
            _ => Queue::Active,
        };
        // In a filtered deck the real due lives in original_due.
        let raw_due = if c.original_deck != 0 {
            c.original_due
        } else {
            c.due
        };
        let (due, new_position) = match state {
            CardState::New => (None, Some(raw_due.clamp(0, u32::MAX as i64) as u32)),
            _ => {
                let at = if raw_due > TIMESTAMP_THRESHOLD {
                    raw_due
                } else {
                    self.col.crt + raw_due * DAY_SECS
                };
                (Some(from_secs(at)), c.data.pos)
            }
        };
        let memory = match (c.data.s, c.data.d) {
            (Some(stability), Some(difficulty)) => Some(MemoryState {
                stability,
                difficulty,
                stability_fast: stability,
            }),
            _ => None,
        };
        let last_review = c
            .data
            .lrt
            .map(from_secs)
            .or_else(|| last_review_ms.map(from_millis));
        Card {
            id: CardId(uuid_from_millis(c.id)),
            note,
            deck,
            ordinal: c.ord.min(u16::MAX as u32) as u16,
            state,
            queue,
            due,
            new_position,
            interval_days: c.interval.max(0) as u32,
            ease_factor: c.factor as f32 / 1000.0,
            reps: c.reps.max(0) as u32,
            lapses: c.lapses.max(0) as u32,
            // Old schedulers packed "steps left today" into the thousands.
            remaining_steps: (c.left.max(0) % 1000) as u32,
            memory,
            desired_retention: c.data.dr,
            last_review,
            flags: (c.flags & 0b111) as u8,
        }
    }

    fn reviews(&mut self) -> Result<()> {
        let existing_cards: HashSet<i64> = self.col.cards.iter().map(|c| c.id).collect();
        for r in &self.col.revlog {
            self.counts.reviews.found += 1;
            let Some(&card) = self.cards.get(&r.card) else {
                let reason = if existing_cards.contains(&r.card) {
                    "its card was skipped"
                } else {
                    "its card was deleted in Anki (history kept there only)"
                };
                self.skipped.add_n("review", reason, 1, None);
                continue;
            };
            let Some(review) = self.convert_review(r, card) else {
                continue;
            };
            self.tx.insert_review(&review)?;
            self.counts.reviews.imported += 1;
        }
        Ok(())
    }

    fn convert_review(&mut self, r: &AnkiRevlog, card: CardId) -> Option<Review> {
        let kind = match r.kind {
            0 => ReviewKind::Learn,
            1 => ReviewKind::Review,
            2 => ReviewKind::Relearn,
            3 => ReviewKind::Filtered,
            4 => ReviewKind::Manual,
            5 => ReviewKind::Rescheduled,
            other => {
                self.skipped
                    .add("review", format!("unknown review type {other}"), r.id);
                return None;
            }
        };
        let rating = match r.ease {
            0 => None,
            n => match u8::try_from(n).ok().and_then(Rating::from_number) {
                Some(rating) => Some(rating),
                None => {
                    self.skipped
                        .add("review", format!("unknown answer button {n}"), r.id);
                    return None;
                }
            },
        };
        Some(Review {
            id: ReviewId(uuid_from_millis(r.id)),
            card,
            reviewed_at: from_millis(r.id),
            rating,
            kind,
            interval_days: interval_days(r.interval),
            last_interval_days: interval_days(r.last_interval),
            ease_factor: r.factor as f32 / 1000.0,
            taken_ms: r.taken_ms.clamp(0, u32::MAX as i64) as u32,
            memory: None,
            actor: Actor::User,
        })
    }

    fn mapped(&self, kind: Kind, anki_id: i64) -> Result<Option<Uuid>> {
        Ok(self.tx.source_id(SOURCE, kind.as_str(), anki_id)?)
    }

    fn map(&self, kind: Kind, anki_id: i64, id: Uuid) -> Result<()> {
        Ok(self.tx.map_source_id(SOURCE, kind.as_str(), anki_id, id)?)
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Deck,
    DeckConfig,
    NoteType,
    Note,
    Card,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Deck => "deck",
            Self::DeckConfig => "deck_config",
            Self::NoteType => "note_type",
            Self::Note => "note",
            Self::Card => "card",
        }
    }
}

/// The deck a card belongs to, looking through filtered decks.
fn home_deck(c: &AnkiCard) -> i64 {
    if c.original_deck != 0 {
        c.original_deck
    } else {
        c.deck
    }
}

/// Anki revlog intervals: negative = seconds, positive = days.
fn interval_days(ivl: i64) -> f32 {
    if ivl < 0 {
        -ivl as f32 / DAY_SECS as f32
    } else {
        ivl as f32
    }
}

fn from_secs(secs: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(secs).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

fn from_millis(ms: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// Anki ids are creation times in milliseconds. Building the UUIDv7 from that
/// time keeps Nexti ids in the same creation order, which browsing and "added"
/// sorting rely on. Implausible ids fall back to now.
fn uuid_from_millis(ms: i64) -> Uuid {
    // 2000-01-01 .. 2200-01-01
    if (946_684_800_000..7_258_118_400_000).contains(&ms) {
        let ms = ms as u64;
        Uuid::new_v7(Timestamp::from_unix(
            NoContext,
            ms / 1000,
            (ms % 1000) as u32 * 1_000_000,
        ))
    } else {
        Uuid::now_v7()
    }
}
