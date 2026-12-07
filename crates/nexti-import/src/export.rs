//! `.apkg` export, for going back to Anki (M8.1).
//!
//! Writes a legacy package: `collection.anki21` (Anki's schema 11, which
//! every Anki since 2.1 imports), a `media` JSON map and the media files
//! numbered `0`, `1`, … Notes keep their guid, so importing into an Anki
//! collection that already has them updates rather than duplicates.
//!
//! Anki ids are millisecond timestamps. Notes, cards and reviews imported
//! from Anki got UUIDv7 ids made from those timestamps, so they keep their
//! Anki ids on the way back; everything else gets the time its id was made,
//! nudged forward on collisions.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use nexti_core::render::strip_html;
use nexti_core::*;
use nexti_store::Store;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use time::OffsetDateTime;
use uuid::Uuid;

const SCHEMA11: &str = "
CREATE TABLE col (id integer primary key, crt integer not null, mod integer not null,
  scm integer not null, ver integer not null, dty integer not null, usn integer not null,
  ls integer not null, conf text not null, models text not null, decks text not null,
  dconf text not null, tags text not null);
CREATE TABLE notes (id integer primary key, guid text not null, mid integer not null,
  mod integer not null, usn integer not null, tags text not null, flds text not null,
  sfld integer not null, csum integer not null, flags integer not null, data text not null);
CREATE TABLE cards (id integer primary key, nid integer not null, did integer not null,
  ord integer not null, mod integer not null, usn integer not null, type integer not null,
  queue integer not null, due integer not null, ivl integer not null, factor integer not null,
  reps integer not null, lapses integer not null, left integer not null, odue integer not null,
  odid integer not null, flags integer not null, data text not null);
CREATE TABLE revlog (id integer primary key, cid integer not null, usn integer not null,
  ease integer not null, ivl integer not null, lastIvl integer not null, factor integer not null,
  time integer not null, type integer not null);
CREATE TABLE graves (usn integer not null, oid integer not null, type integer not null);
CREATE INDEX ix_notes_usn on notes (usn);
CREATE INDEX ix_cards_usn on cards (usn);
CREATE INDEX ix_revlog_usn on revlog (usn);
CREATE INDEX ix_cards_nid on cards (nid);
CREATE INDEX ix_cards_sched on cards (did, queue, due);
CREATE INDEX ix_revlog_cid on revlog (cid);
CREATE INDEX ix_notes_csum on notes (csum);
";

/// What to put in the package.
#[derive(Debug, Clone)]
pub struct ExportOptions {
    /// Only this deck and its subdecks (and the notes with cards there).
    pub deck: Option<DeckId>,
    /// Keep due dates, intervals, FSRS memory and review history. Without
    /// it every card is new, for sharing a deck.
    pub scheduling: bool,
    /// Include the media files the exported notes and templates use.
    pub media: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            deck: None,
            scheduling: true,
            media: true,
        }
    }
}

/// What went into a package.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ExportSummary {
    pub decks: usize,
    pub note_types: usize,
    pub notes: usize,
    pub cards: usize,
    pub reviews: usize,
    pub media: usize,
    /// Media files referenced but missing from the collection folder.
    pub missing_media: Vec<String>,
}

/// Hands out unique Anki ids (millisecond timestamps).
#[derive(Default)]
struct Ids {
    taken: HashSet<i64>,
    map: HashMap<Uuid, i64>,
}

impl Ids {
    fn for_uuid(&mut self, id: Uuid) -> i64 {
        if let Some(&v) = self.map.get(&id) {
            return v;
        }
        let mut v = id
            .get_timestamp()
            .map(|t| {
                let (s, n) = t.to_unix();
                s as i64 * 1000 + n as i64 / 1_000_000
            })
            .filter(|&ms| ms > 0)
            .unwrap_or_else(|| {
                (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
            });
        while !self.taken.insert(v) {
            v += 1;
        }
        self.map.insert(id, v);
        v
    }

    fn fixed(&mut self, id: Uuid, v: i64) {
        self.taken.insert(v);
        self.map.insert(id, v);
    }
}

fn secs(t: OffsetDateTime) -> i64 {
    t.unix_timestamp()
}

/// Anki's note checksum: the first 8 hex digits of the SHA-1 of the first
/// field's text, as a number.
fn checksum(first_field: &str) -> i64 {
    let digest = Sha1::digest(strip_html(first_field).as_bytes());
    i64::from(u32::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3],
    ]))
}

/// Write an `.apkg` of the collection (or one deck) to `out`.
pub fn export_apkg(
    store: &Store,
    media_dir: &Path,
    out: &Path,
    opts: &ExportOptions,
) -> Result<ExportSummary> {
    let now = OffsetDateTime::now_utc();
    let mut summary = ExportSummary::default();
    let all_decks = store.decks()?;
    let decks: Vec<Deck> = match opts.deck {
        None => all_decks.clone(),
        Some(id) => {
            let top = all_decks
                .iter()
                .find(|d| d.id == id)
                .context("no such deck")?;
            let prefix = format!("{}::", top.name.to_lowercase());
            all_decks
                .iter()
                .filter(|d| d.id == id || d.name.to_lowercase().starts_with(&prefix))
                .cloned()
                .collect()
        }
    };
    let deck_set: HashSet<DeckId> = decks.iter().map(|d| d.id).collect();
    let cards: Vec<Card> = store
        .cards()?
        .into_iter()
        .filter(|c| deck_set.contains(&c.deck))
        .collect();
    let note_set: HashSet<NoteId> = cards.iter().map(|c| c.note).collect();
    let notes: Vec<Note> = store
        .notes()?
        .into_iter()
        .filter(|n| note_set.contains(&n.id))
        .collect();
    let type_set: HashSet<NoteTypeId> = notes.iter().map(|n| n.note_type).collect();
    let note_types: Vec<NoteType> = store
        .note_types()?
        .into_iter()
        .filter(|t| type_set.contains(&t.id) || opts.deck.is_none())
        .collect();
    let configs = store.deck_configs()?;

    let mut ids = Ids::default();
    // Anki's Default deck and default preset have id 1.
    ids.fixed(Uuid::nil(), 1);
    let default_deck = decks.iter().find(|d| d.name == "Default").map(|d| d.id);
    if let Some(d) = default_deck {
        ids.fixed(d.0, 1);
    }

    // Presets.
    let mut dconf = serde_json::Map::new();
    let used_configs: HashSet<DeckConfigId> = decks
        .iter()
        .map(|d| d.config.unwrap_or(DeckConfigId(Uuid::nil())))
        .collect();
    let default_config = configs
        .iter()
        .find(|c| c.id.0.is_nil())
        .cloned()
        .unwrap_or_else(nexti_core::study::default_config);
    for c in configs
        .iter()
        .filter(|c| used_configs.contains(&c.id) && !c.id.0.is_nil())
        .chain(std::iter::once(&default_config))
    {
        let id = if c.id.0.is_nil() {
            1
        } else {
            ids.for_uuid(c.id.0)
        };
        dconf.insert(id.to_string(), deck_config_json(id, c, now));
    }

    // Decks: parents first, and Anki's Default deck always exists.
    let mut decks_json = serde_json::Map::new();
    let mut sorted = decks.clone();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    for d in &sorted {
        let id = ids.for_uuid(d.id.0);
        let conf = match d.config {
            Some(c) if !c.0.is_nil() => ids.for_uuid(c.0),
            _ => 1,
        };
        decks_json.insert(
            id.to_string(),
            deck_json(id, &d.name, &d.description, conf, now),
        );
    }
    if !decks_json.contains_key("1") {
        decks_json.insert("1".into(), deck_json(1, "Default", "", 1, now));
    }
    summary.decks = decks.len();

    // Note types.
    let mut models = serde_json::Map::new();
    for nt in &note_types {
        let id = ids.for_uuid(nt.id.0);
        let first_deck = sorted.first().map(|d| ids.for_uuid(d.id.0)).unwrap_or(1);
        let tmpls: Vec<Value> = nt
            .templates
            .iter()
            .enumerate()
            .map(|(i, t)| {
                json!({
                    "name": t.name, "ord": i, "qfmt": t.front, "afmt": t.back,
                    "bqfmt": t.browser_front, "bafmt": t.browser_back,
                    "did": t.target_deck.filter(|d| deck_set.contains(d)).map(|d| ids.for_uuid(d.0)),
                    "bfont": "", "bsize": 0, "id": null,
                })
            })
            .collect();
        let flds: Vec<Value> = nt
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                json!({
                    "name": f.name, "ord": i, "sticky": f.sticky, "rtl": f.rtl,
                    "font": if f.font.is_empty() { "Arial" } else { &f.font },
                    "size": if f.font_size == 0 { 20 } else { f.font_size },
                    "description": f.description, "plainText": f.plain_text,
                    "collapsed": f.collapsed, "excludeFromSearch": f.exclude_from_search,
                    "media": [], "id": null, "tag": null, "preventDeletion": false,
                })
            })
            .collect();
        models.insert(
            id.to_string(),
            json!({
                "id": id, "name": nt.name,
                "type": if nt.kind == NoteTypeKind::Cloze { 1 } else { 0 },
                "mod": secs(now), "usn": -1, "sortf": nt.sort_field, "did": first_deck,
                "tmpls": tmpls, "flds": flds, "css": nt.css,
                "latexPre": nt.latex.preamble, "latexPost": nt.latex.postamble,
                "latexsvg": nt.latex.svg, "req": [], "tags": [], "vers": [],
                "originalStockKind": 0,
            }),
        );
    }
    summary.note_types = note_types.len();

    // The collection file, written to a temp dir then zipped.
    let tmp = tempfile::tempdir()?;
    let db_path = tmp.path().join("collection.anki21");
    let conn = Connection::open(&db_path)?;
    conn.execute_batch(SCHEMA11)?;
    // Day numbers for review cards count from crt (Anki adjusts them to the
    // importing collection's own crt).
    let crt = {
        let earliest = cards
            .iter()
            .filter_map(|c| c.due)
            .map(secs)
            .min()
            .unwrap_or(secs(now));
        let start = earliest.min(secs(now)) - 86_400;
        start - start.rem_euclid(86_400)
    };
    let next_pos = cards
        .iter()
        .filter_map(|c| c.new_position)
        .max()
        .unwrap_or(0)
        + 1;
    let conf = json!({
        "nextPos": next_pos, "curDeck": 1, "activeDecks": [1], "sortType": "noteFld",
        "sortBackwards": false, "schedVer": 2, "creationOffset": 0, "collapseTime": 1200,
        "newSpread": 0, "dueCounts": true, "estTimes": true, "timeLim": 0, "addToCur": true,
    });
    let all_tags: HashSet<&String> = notes.iter().flat_map(|n| &n.tags).collect();
    let tags: serde_json::Map<String, Value> = all_tags
        .into_iter()
        .map(|t| (t.clone(), json!(0)))
        .collect();
    conn.execute(
        "INSERT INTO col VALUES (1, ?1, ?2, ?2, 11, 0, 0, 0, ?3, ?4, ?5, ?6, ?7)",
        params![
            crt,
            now.unix_timestamp() * 1000,
            conf.to_string(),
            Value::Object(models).to_string(),
            Value::Object(decks_json).to_string(),
            Value::Object(dconf).to_string(),
            Value::Object(tags).to_string(),
        ],
    )?;

    let type_by_id: HashMap<NoteTypeId, &NoteType> = note_types.iter().map(|t| (t.id, t)).collect();
    let mut referenced: HashSet<String> = HashSet::new();
    for nt in &note_types {
        for t in &nt.templates {
            referenced.extend(crate::media::references(&t.front));
            referenced.extend(crate::media::references(&t.back));
        }
        referenced.extend(crate::media::references(&nt.css));
    }
    {
        let mut stmt =
            conn.prepare("INSERT INTO notes VALUES (?1, ?2, ?3, ?4, -1, ?5, ?6, ?7, ?8, 0, '')")?;
        for n in &notes {
            let nt = type_by_id.get(&n.note_type);
            let mid = ids.for_uuid(n.note_type.0);
            let sort_idx = nt.map(|t| t.sort_field as usize).unwrap_or(0);
            let sfld = strip_html(n.fields.get(sort_idx).map(String::as_str).unwrap_or(""));
            let csum = checksum(n.fields.first().map(String::as_str).unwrap_or(""));
            for f in &n.fields {
                referenced.extend(crate::media::references(f));
            }
            let tags = if n.tags.is_empty() {
                String::new()
            } else {
                format!(" {} ", n.tags.join(" "))
            };
            stmt.execute(params![
                ids.for_uuid(n.id.0),
                n.guid,
                mid,
                secs(n.modified),
                tags,
                n.fields.join("\u{1f}"),
                sfld,
                csum,
            ])?;
        }
    }
    summary.notes = notes.len();

    {
        let mut stmt = conn.prepare(
            "INSERT INTO cards VALUES (?1, ?2, ?3, ?4, ?5, -1, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0, 0, ?14, ?15)",
        )?;
        let mut pos = 0u32;
        for c in &cards {
            let (ctype, queue, due, ivl, factor, reps, lapses, left, data) = if opts.scheduling {
                card_schedule(c, crt)
            } else {
                pos += 1;
                (0, 0, i64::from(pos), 0, 0, 0, 0, 0, "{}".to_owned())
            };
            let queue = match (opts.scheduling, c.queue) {
                (true, Queue::Suspended) => -1,
                (true, Queue::BuriedSibling) => -2,
                (true, Queue::BuriedManual) => -3,
                (false, Queue::Suspended) => -1,
                _ => queue,
            };
            stmt.execute(params![
                ids.for_uuid(c.id.0),
                ids.for_uuid(c.note.0),
                ids.for_uuid(c.deck.0),
                c.ordinal,
                secs(c.last_review.unwrap_or(now)),
                ctype,
                queue,
                due,
                ivl,
                factor,
                reps,
                lapses,
                left,
                if opts.scheduling { c.flags } else { 0 },
                data,
            ])?;
        }
    }
    summary.cards = cards.len();

    if opts.scheduling {
        let card_set: HashSet<CardId> = cards.iter().map(|c| c.id).collect();
        let mut stmt =
            conn.prepare("INSERT INTO revlog VALUES (?1, ?2, -1, ?3, ?4, ?5, ?6, ?7, ?8)")?;
        let mut reviews: Vec<Review> = store
            .reviews()?
            .into_iter()
            .filter(|r| card_set.contains(&r.card))
            .collect();
        reviews.sort_by_key(|r| r.reviewed_at);
        let mut taken: HashSet<i64> = HashSet::new();
        for r in &reviews {
            let mut id = (r.reviewed_at.unix_timestamp_nanos() / 1_000_000) as i64;
            while !taken.insert(id) {
                id += 1;
            }
            let kind = match r.kind {
                ReviewKind::Learn => 0,
                ReviewKind::Review => 1,
                ReviewKind::Relearn => 2,
                ReviewKind::Filtered => 3,
                ReviewKind::Manual => 4,
                ReviewKind::Rescheduled => 5,
            };
            stmt.execute(params![
                id,
                ids.for_uuid(r.card.0),
                r.rating.map(|r| r as u8).unwrap_or(0),
                anki_interval(r.interval_days),
                anki_interval(r.last_interval_days),
                (r.ease_factor * 1000.0).round() as i64,
                r.taken_ms,
                kind,
            ])?;
            summary.reviews += 1;
        }
    }
    drop(conn);

    // The zip.
    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let deflate: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("collection.anki21", deflate)?;
    zip.write_all(&std::fs::read(&db_path)?)?;
    let mut media_map = serde_json::Map::new();
    if opts.media {
        let mut names: Vec<String> = referenced
            .into_iter()
            .filter(|r| !r.contains("://"))
            .collect();
        names.sort();
        let stored: HashSet<String> = store.media()?.into_iter().map(|m| m.name).collect();
        let stored_only = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for name in names {
            let path = media_dir.join(&name);
            if !stored.contains(&name) || !path.is_file() {
                summary.missing_media.push(name);
                continue;
            }
            let key = media_map.len().to_string();
            zip.start_file(&key, stored_only)?;
            zip.write_all(&std::fs::read(&path)?)?;
            media_map.insert(key, json!(name));
            summary.media += 1;
        }
    }
    zip.start_file("media", deflate)?;
    zip.write_all(Value::Object(media_map).to_string().as_bytes())?;
    zip.finish()?;
    Ok(summary)
}

/// Anki logs intervals as days, or negative seconds when under a day.
fn anki_interval(days: f32) -> i64 {
    if days >= 1.0 || days == 0.0 {
        days.round() as i64
    } else {
        -((days * 86_400.0).round() as i64)
    }
}

type Sched = (i64, i64, i64, i64, i64, u32, u32, u32, String);

/// type, queue, due, ivl, factor, reps, lapses, left and data for a card.
fn card_schedule(c: &Card, crt: i64) -> Sched {
    let factor = (c.ease_factor * 1000.0).round() as i64;
    let mut data = serde_json::Map::new();
    if let Some(m) = c.memory {
        data.insert("s".into(), json!(m.stability));
        data.insert("d".into(), json!(m.difficulty));
    }
    if let Some(dr) = c.desired_retention {
        data.insert("dr".into(), json!(dr));
    }
    if let Some(l) = c.last_review {
        data.insert("lrt".into(), json!(secs(l)));
    }
    if c.state != CardState::New
        && let Some(p) = c.new_position
    {
        data.insert("pos".into(), json!(p));
    }
    let data = Value::Object(data).to_string();
    let day = |t: OffsetDateTime| (secs(t) - crt).div_euclid(86_400);
    let ivl = i64::from(c.interval_days);
    match c.state {
        CardState::New => (
            0,
            0,
            i64::from(c.new_position.unwrap_or(0)),
            0,
            0,
            c.reps,
            c.lapses,
            0,
            data,
        ),
        CardState::Review => {
            let due = c.due.map(day).unwrap_or(0);
            (2, 2, due, ivl, factor, c.reps, c.lapses, 0, data)
        }
        CardState::Learning | CardState::Relearning => {
            let ctype = if c.state == CardState::Learning { 1 } else { 3 };
            let due_at = c.due.unwrap_or(OffsetDateTime::UNIX_EPOCH);
            // Steps of a day or more are "interday" (queue 3, due in days).
            let interday = c
                .last_review
                .is_some_and(|l| (due_at - l).whole_hours() >= 20);
            let (queue, due) = if interday {
                (3, day(due_at))
            } else {
                (1, secs(due_at))
            };
            (
                ctype,
                queue,
                due,
                ivl,
                factor,
                c.reps,
                c.lapses,
                c.remaining_steps,
                data,
            )
        }
    }
}

fn deck_json(id: i64, name: &str, desc: &str, conf: i64, now: OffsetDateTime) -> Value {
    json!({
        "id": id, "name": name, "desc": desc, "mod": secs(now), "usn": -1, "dyn": 0,
        "conf": conf, "collapsed": false, "browserCollapsed": false,
        "newToday": [0, 0], "revToday": [0, 0], "lrnToday": [0, 0], "timeToday": [0, 0],
        "extendNew": 0, "extendRev": 0,
    })
}

fn deck_config_json(id: i64, c: &DeckConfig, now: OffsetDateTime) -> Value {
    json!({
        "id": id, "name": c.name, "mod": secs(now), "usn": -1, "dyn": false,
        "maxTaken": 60, "timer": 0, "autoplay": c.autoplay_audio, "replayq": c.replay_question_audio,
        "new": {
            "delays": c.learn_steps_mins, "ints": [1, 4, 0], "initialFactor": 2500,
            "order": 1, "perDay": c.new_per_day, "bury": c.bury_new_siblings,
        },
        "rev": {
            "perDay": c.reviews_per_day, "ease4": 1.3, "ivlFct": 1.0, "maxIvl": c.max_interval_days,
            "bury": c.bury_review_siblings, "hardFactor": 1.2,
        },
        "lapse": {
            "delays": c.relearn_steps_mins, "mult": 0.0, "minInt": 1,
            "leechFails": c.leech_threshold, "leechAction": if c.leech_suspend { 0 } else { 1 },
        },
        "buryInterdayLearning": c.bury_interday_learning_siblings,
        "desiredRetention": c.desired_retention,
        "fsrsParams6": c.fsrs_params,
        "fsrsWeights": [], "fsrsParams5": [],
    })
}

/// Write Nexti's own full export (M8.2): a zip with `collection.json` (every
/// deck, preset, note type, note, card, review and change, in an open,
/// documented shape), `collection.sqlite` (a consistent copy of the
/// collection file) and `media/` with every media file.
pub fn export_full(store: &Store, media_dir: &Path, out: &Path) -> Result<ExportSummary> {
    let now = OffsetDateTime::now_utc();
    let decks = store.decks()?;
    let note_types = store.note_types()?;
    let notes = store.notes()?;
    let cards = store.cards()?;
    let reviews = store.reviews()?;
    let media = store.media()?;
    let changes: Vec<Value> = store
        .changes()?
        .into_iter()
        .map(|(c, status)| json!({ "change": c, "status": status }))
        .collect();
    let doc = json!({
        "format": "nexti-full-export",
        "version": 1,
        "schema_version": nexti_store::SCHEMA_VERSION,
        "exported_at": now.format(&time::format_description::well_known::Rfc3339)?,
        "deck_configs": store.deck_configs()?,
        "decks": decks,
        "note_types": note_types,
        "notes": notes,
        "cards": cards,
        "reviews": reviews,
        "changes": changes,
        "media": media.iter().map(|m| json!({"name": m.name, "sha1": m.sha1, "size": m.size})).collect::<Vec<_>>(),
    });

    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("collection.sqlite");
    store
        .conn()
        .execute("VACUUM INTO ?1", [db.to_string_lossy().as_ref()])?;

    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let deflate = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("collection.json", deflate)?;
    serde_json::to_writer_pretty(&mut zip, &doc)?;
    zip.start_file("collection.sqlite", deflate)?;
    zip.write_all(&std::fs::read(&db)?)?;
    let mut summary = ExportSummary {
        decks: decks.len(),
        note_types: note_types.len(),
        notes: notes.len(),
        cards: cards.len(),
        reviews: reviews.len(),
        ..Default::default()
    };
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for m in &media {
        let path = media_dir.join(&m.name);
        if !path.is_file() {
            summary.missing_media.push(m.name.clone());
            continue;
        }
        zip.start_file(format!("media/{}", m.name), stored)?;
        zip.write_all(&std::fs::read(&path)?)?;
        summary.media += 1;
    }
    zip.finish()?;
    Ok(summary)
}
