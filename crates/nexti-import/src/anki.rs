//! Reading an extracted Anki collection into plain structs (M1.2, M1.3).
//!
//! Anki has two collection schemas worth supporting:
//!
//! - **schema 11** (`collection.anki2`, `collection.anki21`): note types, decks
//!   and presets are JSON blobs in the single `col` row.
//! - **schema 18** (`collection.anki21b`): they live in their own tables
//!   (`notetypes`, `fields`, `templates`, `decks`, `deck_config`) with protobuf
//!   `config` blobs, and deck names use `\x1f` instead of `::`.
//!
//! `notes`, `cards` and `revlog` are the same in both. This module only reads;
//! mapping into Nexti happens in `convert`.

use std::cmp::Ordering;
use std::path::Path;

use anyhow::{Context, Result, bail};
use prost::Message;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::proto;

#[derive(Debug, Clone)]
pub struct AnkiCollection {
    pub schema: u32,
    /// Collection creation time (seconds), aligned to the day rollover. Review
    /// due dates count days from here.
    pub crt: i64,
    pub decks: Vec<AnkiDeck>,
    pub deck_configs: Vec<AnkiDeckConfig>,
    pub notetypes: Vec<AnkiNotetype>,
    pub notes: Vec<AnkiNote>,
    pub cards: Vec<AnkiCard>,
    pub revlog: Vec<AnkiRevlog>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiDeck {
    pub id: i64,
    /// Full name with `::` separators.
    pub name: String,
    pub description: String,
    pub filtered: bool,
    pub config_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiDeckConfig {
    pub id: i64,
    pub name: String,
    pub new_per_day: u32,
    pub reviews_per_day: u32,
    pub learn_steps: Vec<f32>,
    pub relearn_steps: Vec<f32>,
    pub desired_retention: f32,
    /// FSRS parameters and the FSRS version they belong to (4, 5 or 6).
    pub fsrs_params: Vec<f32>,
    pub fsrs_version: u8,
    pub max_interval: u32,
    pub bury_new: bool,
    pub bury_reviews: bool,
    pub bury_interday: bool,
    pub leech_threshold: u32,
    pub leech_suspend: bool,
    pub autoplay_audio: bool,
    pub replay_question_audio: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiNotetype {
    pub id: i64,
    pub name: String,
    pub cloze: bool,
    pub css: String,
    pub sort_field: u32,
    pub latex_pre: String,
    pub latex_post: String,
    pub latex_svg: bool,
    pub fields: Vec<AnkiField>,
    pub templates: Vec<AnkiTemplate>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiField {
    pub ord: u32,
    pub name: String,
    pub description: String,
    pub font: String,
    pub font_size: u32,
    pub rtl: bool,
    pub sticky: bool,
    pub plain_text: bool,
    pub collapsed: bool,
    pub exclude_from_search: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiTemplate {
    pub ord: u32,
    pub name: String,
    pub front: String,
    pub back: String,
    pub browser_front: String,
    pub browser_back: String,
    /// Deck override for new cards, 0 when unset.
    pub target_deck: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiNote {
    pub id: i64,
    pub guid: String,
    pub notetype: i64,
    pub mtime_secs: i64,
    pub tags: Vec<String>,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiCard {
    pub id: i64,
    pub note: i64,
    pub deck: i64,
    pub ord: u32,
    /// 0 new, 1 learning, 2 review, 3 relearning.
    pub ctype: i64,
    /// -3 buried (manual), -2 buried (sibling), -1 suspended, 0 new,
    /// 1 learning (due is a timestamp), 2 review, 3 interday learning (due is a
    /// day number), 4 preview.
    pub queue: i64,
    pub due: i64,
    pub interval: i64,
    pub factor: i64,
    pub reps: i64,
    pub lapses: i64,
    pub left: i64,
    /// Home deck and due when the card sits in a filtered deck, else 0.
    pub original_due: i64,
    pub original_deck: i64,
    pub flags: i64,
    pub data: CardData,
}

/// The JSON in `cards.data` (Anki 23.10+), holding FSRS state.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct CardData {
    /// Original new-card position, kept while the card is out of the new queue.
    #[serde(default)]
    pub pos: Option<u32>,
    #[serde(default)]
    pub s: Option<f32>,
    #[serde(default)]
    pub d: Option<f32>,
    #[serde(default)]
    pub dr: Option<f32>,
    /// Last review time (seconds).
    #[serde(default)]
    pub lrt: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnkiRevlog {
    /// Milliseconds since the epoch the review happened.
    pub id: i64,
    pub card: i64,
    /// 0 for manual entries, else 1-4.
    pub ease: i64,
    /// Negative = seconds, positive = days.
    pub interval: i64,
    pub last_interval: i64,
    pub factor: i64,
    pub taken_ms: i64,
    /// 0 learn, 1 review, 2 relearn, 3 filtered, 4 manual, 5 rescheduled.
    pub kind: i64,
}

/// Case-insensitive collation Anki registers as `unicase`. Schema 18 indexes
/// use it, and SQLite refuses to touch those tables without it.
fn unicase(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

pub fn read_collection(path: &Path) -> Result<AnkiCollection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .context("opening Anki collection")?;
    conn.create_collation("unicase", unicase)?;

    let (schema, crt): (u32, i64) = conn
        .query_row("SELECT ver, crt FROM col", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .context("reading collection header; is this an Anki collection?")?;

    let (decks, deck_configs, notetypes) = match schema {
        11 => read_schema11(&conn)?,
        // 15-17 were short-lived development schemas with the same layout.
        15..=18 => read_schema18(&conn)?,
        other => bail!("unsupported Anki collection schema {other}"),
    };

    Ok(AnkiCollection {
        schema,
        crt,
        decks,
        deck_configs,
        notetypes,
        notes: read_notes(&conn)?,
        cards: read_cards(&conn)?,
        revlog: read_revlog(&conn)?,
    })
}

type Meta = (Vec<AnkiDeck>, Vec<AnkiDeckConfig>, Vec<AnkiNotetype>);

fn read_schema11(conn: &Connection) -> Result<Meta> {
    let (models, decks, dconf): (String, String, String) =
        conn.query_row("SELECT models, decks, dconf FROM col", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    let models: serde_json::Map<String, Value> =
        serde_json::from_str(&models).context("parsing note types (col.models)")?;
    let decks: serde_json::Map<String, Value> =
        serde_json::from_str(&decks).context("parsing decks (col.decks)")?;
    let dconf: serde_json::Map<String, Value> =
        serde_json::from_str(&dconf).context("parsing deck options (col.dconf)")?;

    let decks = decks
        .values()
        .map(|d| AnkiDeck {
            id: int(d, "id"),
            name: string(d, "name"),
            description: string(d, "desc"),
            filtered: int(d, "dyn") != 0,
            config_id: d.get("conf").and_then(as_i64),
        })
        .collect();

    let deck_configs = dconf
        .values()
        .map(|c| {
            let new = c.get("new").cloned().unwrap_or(Value::Null);
            let rev = c.get("rev").cloned().unwrap_or(Value::Null);
            let lapse = c.get("lapse").cloned().unwrap_or(Value::Null);
            let (fsrs_params, fsrs_version) = pick_fsrs(
                floats(c, "fsrsParams6"),
                floats(c, "fsrsParams5"),
                floats(c, "fsrsWeights"),
            );
            AnkiDeckConfig {
                id: int(c, "id"),
                name: string(c, "name"),
                new_per_day: int(&new, "perDay") as u32,
                reviews_per_day: int(&rev, "perDay") as u32,
                learn_steps: floats(&new, "delays"),
                relearn_steps: floats(&lapse, "delays"),
                desired_retention: c
                    .get("desiredRetention")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.9) as f32,
                fsrs_params,
                fsrs_version,
                max_interval: int(&rev, "maxIvl") as u32,
                bury_new: boolean(&new, "bury"),
                bury_reviews: boolean(&rev, "bury"),
                bury_interday: boolean(c, "buryInterdayLearning"),
                leech_threshold: int(&lapse, "leechFails") as u32,
                // Legacy leechAction: 0 suspend, 1 tag only.
                leech_suspend: int(&lapse, "leechAction") == 0,
                autoplay_audio: c.get("autoplay").and_then(Value::as_bool).unwrap_or(true),
                replay_question_audio: c.get("replayq").and_then(Value::as_bool).unwrap_or(true),
            }
        })
        .collect();

    let notetypes = models
        .values()
        .map(|m| {
            let mut fields: Vec<AnkiField> = m
                .get("flds")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|f| AnkiField {
                    ord: int(f, "ord") as u32,
                    name: string(f, "name"),
                    description: string(f, "description"),
                    font: string(f, "font"),
                    font_size: int(f, "size") as u32,
                    rtl: boolean(f, "rtl"),
                    sticky: boolean(f, "sticky"),
                    plain_text: boolean(f, "plainText"),
                    collapsed: boolean(f, "collapsed"),
                    exclude_from_search: boolean(f, "excludeFromSearch"),
                })
                .collect();
            fields.sort_by_key(|f| f.ord);
            let mut templates: Vec<AnkiTemplate> = m
                .get("tmpls")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|t| AnkiTemplate {
                    ord: int(t, "ord") as u32,
                    name: string(t, "name"),
                    front: string(t, "qfmt"),
                    back: string(t, "afmt"),
                    browser_front: string(t, "bqfmt"),
                    browser_back: string(t, "bafmt"),
                    target_deck: int(t, "did"),
                })
                .collect();
            templates.sort_by_key(|t| t.ord);
            AnkiNotetype {
                id: int(m, "id"),
                name: string(m, "name"),
                cloze: int(m, "type") == 1,
                css: string(m, "css"),
                sort_field: int(m, "sortf") as u32,
                latex_pre: string(m, "latexPre"),
                latex_post: string(m, "latexPost"),
                latex_svg: boolean(m, "latexsvg"),
                fields,
                templates,
            }
        })
        .collect();

    Ok((decks, deck_configs, notetypes))
}

fn read_schema18(conn: &Connection) -> Result<Meta> {
    let mut decks = Vec::new();
    let mut stmt = conn.prepare("SELECT id, name, kind FROM decks")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let name: String = r.get(1)?;
        let kind = proto::DeckKind::decode(r.get_ref(2)?.as_blob()?)
            .with_context(|| format!("reading deck {name}"))?;
        let (description, filtered, config_id) = match (kind.normal, kind.filtered) {
            (Some(n), _) => (n.description, false, Some(n.config_id)),
            (None, Some(_)) => (String::new(), true, None),
            (None, None) => (String::new(), false, None),
        };
        decks.push(AnkiDeck {
            id,
            name: name.replace('\x1f', "::"),
            description,
            filtered,
            config_id,
        });
    }

    let mut deck_configs = Vec::new();
    let mut stmt = conn.prepare("SELECT id, name, config FROM deck_config")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(1)?;
        let c = proto::DeckConfigProto::decode(r.get_ref(2)?.as_blob()?)
            .with_context(|| format!("reading deck options {name}"))?;
        let (fsrs_params, fsrs_version) =
            pick_fsrs(c.fsrs_params_6, c.fsrs_params_5, c.fsrs_params_4);
        deck_configs.push(AnkiDeckConfig {
            id: r.get(0)?,
            name,
            new_per_day: c.new_per_day,
            reviews_per_day: c.reviews_per_day,
            learn_steps: c.learn_steps,
            relearn_steps: c.relearn_steps,
            desired_retention: if c.desired_retention > 0.0 {
                c.desired_retention
            } else {
                0.9
            },
            fsrs_params,
            fsrs_version,
            max_interval: c.maximum_review_interval,
            bury_new: c.bury_new,
            bury_reviews: c.bury_reviews,
            bury_interday: c.bury_interday_learning,
            leech_threshold: c.leech_threshold,
            // Protobuf LeechAction: 0 suspend, 1 tag only.
            leech_suspend: c.leech_action == 0,
            autoplay_audio: !c.disable_autoplay,
            replay_question_audio: !c.skip_question_when_replaying_answer,
        });
    }

    let mut notetypes = Vec::new();
    let mut stmt = conn.prepare("SELECT id, name, config FROM notetypes")?;
    let mut fields_stmt =
        conn.prepare("SELECT ord, name, config FROM fields WHERE ntid = ?1 ORDER BY ord")?;
    let mut templates_stmt =
        conn.prepare("SELECT ord, name, config FROM templates WHERE ntid = ?1 ORDER BY ord")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let name: String = r.get(1)?;
        let c = proto::NotetypeConfig::decode(r.get_ref(2)?.as_blob()?)
            .with_context(|| format!("reading note type {name}"))?;

        let mut fields = Vec::new();
        let mut frows = fields_stmt.query([id])?;
        while let Some(f) = frows.next()? {
            let fc = proto::FieldConfig::decode(f.get_ref(2)?.as_blob()?)?;
            fields.push(AnkiField {
                ord: f.get(0)?,
                name: f.get(1)?,
                description: fc.description,
                font: fc.font_name,
                font_size: fc.font_size,
                rtl: fc.rtl,
                sticky: fc.sticky,
                plain_text: fc.plain_text,
                collapsed: fc.collapsed,
                exclude_from_search: fc.exclude_from_search,
            });
        }

        let mut templates = Vec::new();
        let mut trows = templates_stmt.query([id])?;
        while let Some(t) = trows.next()? {
            let tc = proto::TemplateConfig::decode(t.get_ref(2)?.as_blob()?)?;
            templates.push(AnkiTemplate {
                ord: t.get(0)?,
                name: t.get(1)?,
                front: tc.q_format,
                back: tc.a_format,
                browser_front: tc.q_format_browser,
                browser_back: tc.a_format_browser,
                target_deck: tc.target_deck_id,
            });
        }

        notetypes.push(AnkiNotetype {
            id,
            name,
            cloze: c.kind == 1,
            css: c.css,
            sort_field: c.sort_field_idx,
            latex_pre: c.latex_pre,
            latex_post: c.latex_post,
            latex_svg: c.latex_svg,
            fields,
            templates,
        });
    }

    Ok((decks, deck_configs, notetypes))
}

fn read_notes(conn: &Connection) -> Result<Vec<AnkiNote>> {
    let mut stmt = conn.prepare("SELECT id, guid, mid, mod, tags, flds FROM notes ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        let tags: String = r.get(4)?;
        let flds: String = r.get(5)?;
        Ok(AnkiNote {
            id: r.get(0)?,
            guid: r.get(1)?,
            notetype: r.get(2)?,
            mtime_secs: r.get(3)?,
            tags: tags.split_whitespace().map(str::to_owned).collect(),
            fields: flds.split('\x1f').map(str::to_owned).collect(),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read_cards(conn: &Connection) -> Result<Vec<AnkiCard>> {
    let mut stmt = conn.prepare(
        "SELECT id, nid, did, ord, type, queue, due, ivl, factor, reps, lapses, left,
                odue, odid, flags, data
         FROM cards ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        let data: String = r.get(15)?;
        Ok(AnkiCard {
            id: r.get(0)?,
            note: r.get(1)?,
            deck: r.get(2)?,
            ord: r.get(3)?,
            ctype: r.get(4)?,
            queue: r.get(5)?,
            due: r.get(6)?,
            interval: r.get(7)?,
            factor: r.get(8)?,
            reps: r.get(9)?,
            lapses: r.get(10)?,
            left: r.get(11)?,
            original_due: r.get(12)?,
            original_deck: r.get(13)?,
            flags: r.get(14)?,
            // Older collections have "" here; malformed JSON is treated the
            // same way rather than failing the whole import.
            data: serde_json::from_str(&data).unwrap_or_default(),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read_revlog(conn: &Connection) -> Result<Vec<AnkiRevlog>> {
    let mut stmt = conn.prepare(
        "SELECT id, cid, ease, ivl, lastIvl, factor, time, type FROM revlog ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(AnkiRevlog {
            id: r.get(0)?,
            card: r.get(1)?,
            ease: r.get(2)?,
            interval: r.get(3)?,
            last_interval: r.get(4)?,
            factor: r.get(5)?,
            taken_ms: r.get(6)?,
            kind: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Prefer the newest FSRS parameter set that is filled in.
fn pick_fsrs(v6: Vec<f32>, v5: Vec<f32>, v4: Vec<f32>) -> (Vec<f32>, u8) {
    if !v6.is_empty() {
        (v6, 6)
    } else if !v5.is_empty() {
        (v5, 5)
    } else if !v4.is_empty() {
        (v4, 4)
    } else {
        (Vec::new(), 0)
    }
}

// Lenient JSON accessors: schema 11 blobs written by two decades of Anki
// versions and add-ons disagree on types (ids as strings, bools as 0/1).

fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.parse().ok(),
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

fn int(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(as_i64).unwrap_or(0)
}

fn string(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn boolean(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(other) => as_i64(other).unwrap_or(0) != 0,
        None => false,
    }
}

fn floats(v: &Value, key: &str) -> Vec<f32> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_f64)
                .map(|f| f as f32)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::Package;
    use crate::test_support::fixture;

    fn read(name: &str) -> AnkiCollection {
        let pkg = Package::open(&fixture(name)).unwrap();
        read_collection(pkg.collection_path()).unwrap()
    }

    /// Both schemas must read to the same thing.
    #[test]
    fn schemas_agree() {
        let modern = read("sample-modern.apkg");
        let legacy = read("sample-legacy.apkg");
        let anki2 = read("sample-anki2.apkg");
        assert_eq!(modern.schema, 18);
        assert_eq!(legacy.schema, 11);

        for other in [&legacy, &anki2] {
            let sort_decks = |c: &AnkiCollection| {
                let mut d = c.decks.clone();
                d.sort_by_key(|d| d.id);
                d
            };
            assert_eq!(sort_decks(&modern), sort_decks(other));
            let sort_nt = |c: &AnkiCollection| {
                let mut n = c.notetypes.clone();
                n.sort_by_key(|n| n.id);
                n
            };
            assert_eq!(sort_nt(&modern), sort_nt(other));
            let sort_conf = |c: &AnkiCollection| {
                let mut n = c.deck_configs.clone();
                n.sort_by_key(|n| n.id);
                n
            };
            assert_eq!(sort_conf(&modern), sort_conf(other));
            assert_eq!(modern.notes, other.notes);
            assert_eq!(modern.cards, other.cards);
            assert_eq!(modern.revlog, other.revlog);
        }
    }

    #[test]
    fn reads_fixture_contents() {
        let c = read("sample-modern.apkg");
        let names: Vec<_> = c.decks.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"Science::Physics"));
        assert!(
            c.decks
                .iter()
                .any(|d| d.name == "Filtered::Biology" && d.filtered)
        );

        let physics = c
            .decks
            .iter()
            .find(|d| d.name == "Science::Physics")
            .unwrap();
        assert!(physics.description.contains("<b>Nexti</b>"));
        let preset = c
            .deck_configs
            .iter()
            .find(|p| Some(p.id) == physics.config_id)
            .unwrap();
        assert_eq!(preset.name, "Physics (FSRS)");
        assert_eq!(preset.fsrs_version, 6);
        assert_eq!(preset.fsrs_params.len(), 21);
        assert!((preset.desired_retention - 0.85).abs() < 1e-6);
        assert_eq!((preset.new_per_day, preset.reviews_per_day), (15, 150));

        let vocab = c
            .notetypes
            .iter()
            .find(|n| n.name == "Vocab (Nexti fixture)")
            .unwrap();
        let fields: Vec<_> = vocab.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(fields, ["Word", "Reading", "Meaning", "Audio"]);
        assert_eq!(vocab.templates.len(), 2);
        assert!(vocab.templates[0].back.contains("{{furigana:Reading}}"));
        assert!(vocab.css.contains("Noto Sans JP"));
        assert!(c.notetypes.iter().any(|n| n.name == "Cloze" && n.cloze));

        assert_eq!(c.notes.len(), 8);
        assert_eq!(c.cards.len(), 13);
        assert_eq!(c.revlog.len(), 6);
        let reviewed = c.cards.iter().filter(|c| c.data.s.is_some()).count();
        assert!(reviewed >= 4, "FSRS memory on reviewed cards");
        assert_eq!(c.cards.iter().filter(|c| c.original_deck != 0).count(), 2);
    }
}
