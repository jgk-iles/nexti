//! Editing note types: rename, add, remove and reorder fields and card
//! templates, and change templates and CSS.
//!
//! Every surface describes an edit the same way, as a [`NoteTypeEdit`]: the
//! note type's new fields and templates in order, each naming the old one it
//! continues (`from`). [`Collection::update_note_type_op`] turns that into an
//! [`Op::UpdateNoteType`] with index maps, which goes through `submit` like
//! any other write (so agents and tokens propose it).

use std::collections::HashSet;

use nexti_core::ops::Op;
use nexti_core::render::{CardContext, RenderedCard, card_ordinals, render_card};
use nexti_core::*;
use serde::{Deserialize, Serialize};

use crate::agent::invalid;
use crate::{AgentResult, Collection};

/// A change to a note type, by name. Anything left out stays as it is.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NoteTypeEdit {
    /// The note type's new name.
    #[serde(default)]
    pub name: Option<String>,
    /// All fields of the note type, in their new order. Leave out to keep
    /// the fields.
    #[serde(default)]
    pub fields: Option<Vec<FieldEdit>>,
    /// All card templates, in their new order. Leave out to keep them.
    /// Cloze note types have exactly one.
    #[serde(default)]
    pub templates: Option<Vec<TemplateEdit>>,
    /// The new styling shared by all cards of this type.
    #[serde(default)]
    pub css: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FieldEdit {
    pub name: String,
    /// The current field whose contents it keeps (to rename or move a
    /// field). Defaults to the field with the same name; a name that is new
    /// makes an empty field.
    #[serde(default)]
    pub from: Option<String>,
    /// Hint shown in the editor.
    #[serde(default)]
    pub description: Option<String>,
    /// Keep the value when adding the next note.
    #[serde(default)]
    pub sticky: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TemplateEdit {
    pub name: String,
    /// The current template it continues, keeping its cards. Defaults to the
    /// template with the same name; a name that is new makes a new card
    /// type.
    #[serde(default)]
    pub from: Option<String>,
    /// Front template HTML. Defaults to the source template's.
    #[serde(default)]
    pub front: Option<String>,
    /// Back template HTML. Defaults to the source template's.
    #[serde(default)]
    pub back: Option<String>,
}

/// How many notes and cards an edit to a note type touches.
#[derive(Debug, Clone, Serialize)]
pub struct NoteTypeUsage {
    pub notes: usize,
    /// Cards per template, by ordinal.
    pub cards: Vec<usize>,
}

impl Collection {
    /// A note type by name, or by id.
    pub fn note_type(&self, name_or_id: &str) -> AgentResult<NoteType> {
        let all = self.store.note_types()?;
        if let Some(nt) = all
            .iter()
            .find(|n| n.name == name_or_id || n.id.0.to_string() == name_or_id)
        {
            return Ok(nt.clone());
        }
        let names: Vec<String> = all.iter().map(|n| n.name.clone()).collect();
        Err(invalid(format!(
            "no note type named {name_or_id:?}; available: {names:?}"
        )))
    }

    /// How many notes use a note type, and how many cards each template has.
    pub fn note_type_usage(&self, id: NoteTypeId) -> AgentResult<NoteTypeUsage> {
        let id = id.0.to_string();
        let notes: i64 = self.store.conn.query_row(
            "SELECT COUNT(*) FROM notes WHERE note_type = ?1",
            [&id],
            |r| r.get(0),
        )?;
        let mut stmt = self.store.conn.prepare_cached(
            "SELECT c.ordinal, COUNT(*) FROM cards c JOIN notes n ON n.id = c.note
             WHERE n.note_type = ?1 GROUP BY c.ordinal",
        )?;
        let mut cards = Vec::new();
        let mut rows = stmt.query([&id])?;
        while let Some(r) = rows.next()? {
            let ord: usize = r.get::<_, i64>(0)? as usize;
            let n: i64 = r.get(1)?;
            if cards.len() <= ord {
                cards.resize(ord + 1, 0);
            }
            cards[ord] = n as usize;
        }
        Ok(NoteTypeUsage {
            notes: notes as usize,
            cards,
        })
    }

    /// The op for an edit to the note type named (or with the id)
    /// `note_type`. Checks names; `submit` checks the rest.
    pub fn update_note_type_op(&self, note_type: &str, edit: &NoteTypeEdit) -> AgentResult<Op> {
        let old = self.note_type(note_type)?;
        let (new, field_map, template_map) = apply_edit(&old, edit)?;
        if new == old
            && field_map
                .iter()
                .enumerate()
                .all(|(i, m)| *m == Some(i as u32))
        {
            return Err(invalid("nothing to change"));
        }
        Ok(Op::UpdateNoteType {
            note_type: new,
            field_map,
            template_map,
        })
    }

    /// Render the cards a note would make under an edited note type, without
    /// saving anything. Uses `sample` (a note of this type) or else the most
    /// recently changed note of the type; with no notes, field names stand in
    /// for their values.
    pub fn preview_note_type_edit(
        &self,
        note_type: &str,
        edit: &NoteTypeEdit,
        sample: Option<NoteId>,
    ) -> AgentResult<Vec<RenderedCard>> {
        let old = self.note_type(note_type)?;
        let (new, field_map, _) = apply_edit(&old, edit)?;
        let old_values: Option<Vec<String>> = match sample {
            Some(id) => {
                let (nt, fields): (String, String) = self
                    .store
                    .conn
                    .query_row(
                        "SELECT note_type, fields FROM notes WHERE id = ?1",
                        [id.0.to_string()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(|_| invalid("no such note"))?;
                if nt != old.id.0.to_string() {
                    return Err(invalid("that note is of another note type"));
                }
                Some(serde_json::from_str(&fields)?)
            }
            None => {
                let mut stmt = self.store.conn.prepare_cached(
                    "SELECT fields FROM notes WHERE note_type = ?1 ORDER BY modified_ms DESC LIMIT 1",
                )?;
                let mut rows = stmt.query([old.id.0.to_string()])?;
                match rows.next()? {
                    Some(r) => Some(serde_json::from_str(&r.get::<_, String>(0)?)?),
                    None => None,
                }
            }
        };
        let values: Vec<String> = match old_values {
            Some(old_values) => remap_fields(&old_values, &field_map),
            None => new.fields.iter().map(|f| format!("({})", f.name)).collect(),
        };
        let mut ords = card_ordinals(&new, &values);
        if ords.is_empty() && new.kind == NoteTypeKind::Standard {
            // Show every template, even ones this note leaves blank.
            ords = (0..new.templates.len() as u16).collect();
        }
        Ok(ords
            .into_iter()
            .map(|ordinal| {
                render_card(&CardContext {
                    note_type: &new,
                    fields: &values,
                    tags: &[],
                    deck: "",
                    ordinal,
                    flag: 0,
                })
            })
            .collect())
    }

    /// Check an `UpdateNoteType` op against the collection.
    pub(crate) fn validate_note_type_update(
        &self,
        note_type: &NoteType,
        field_map: &[Option<u32>],
        template_map: &[Option<u32>],
    ) -> AgentResult<()> {
        let all = self.store.note_types()?;
        let old = all
            .iter()
            .find(|n| n.id == note_type.id)
            .ok_or_else(|| invalid("note type does not exist"))?;
        if all
            .iter()
            .any(|n| n.id != note_type.id && n.name == note_type.name)
        {
            return Err(invalid(format!(
                "a note type named {:?} already exists",
                note_type.name
            )));
        }
        check_shape(old, note_type, field_map, template_map)?;
        let usage = self.note_type_usage(old.id)?;
        let kept: HashSet<u32> = template_map.iter().flatten().copied().collect();
        if old.kind == NoteTypeKind::Standard {
            for (ord, &n) in usage.cards.iter().enumerate() {
                if n > 0 && !kept.contains(&(ord as u32)) {
                    let name = old
                        .templates
                        .get(ord)
                        .map(|t| t.name.as_str())
                        .unwrap_or("?");
                    return Err(invalid(format!(
                        "template {name:?} has {n} cards; delete or move those notes first, \
                         or keep the template"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// For each new field or template, the index of the old one it continues.
type IndexMap = Vec<Option<u32>>;

/// The note type after `edit`, with the field and template maps.
fn apply_edit(old: &NoteType, edit: &NoteTypeEdit) -> AgentResult<(NoteType, IndexMap, IndexMap)> {
    let mut new = old.clone();
    if let Some(name) = &edit.name {
        new.name = name.trim().to_owned();
    }
    if let Some(css) = &edit.css {
        new.css = css.clone();
    }
    let mut field_map: Vec<Option<u32>> = (0..old.fields.len() as u32).map(Some).collect();
    if let Some(fields) = &edit.fields {
        new.fields.clear();
        field_map.clear();
        for f in fields {
            let src = f.from.as_deref().unwrap_or(&f.name);
            let idx = old.fields.iter().position(|o| o.name == src);
            if f.from.is_some() && idx.is_none() {
                return Err(invalid(format!("there is no field {src:?} to keep")));
            }
            let mut def = idx
                .map(|i| old.fields[i].clone())
                .unwrap_or_else(|| FieldDef::named(""));
            def.name = f.name.trim().to_owned();
            if let Some(d) = &f.description {
                def.description = d.clone();
            }
            if let Some(s) = f.sticky {
                def.sticky = s;
            }
            new.fields.push(def);
            field_map.push(idx.map(|i| i as u32));
        }
        // Keep the sort column on the same field when it survives.
        new.sort_field = field_map
            .iter()
            .position(|m| *m == Some(old.sort_field))
            .unwrap_or(0) as u32;
    }
    // Renamed fields: point the templates at the new names, as Anki does.
    let renames: Vec<(&str, &str)> = field_map
        .iter()
        .zip(&new.fields)
        .filter_map(|(m, f)| {
            m.map(|i| old.fields[i as usize].name.as_str())
                .filter(|o| *o != f.name)
                .map(|o| (o, f.name.as_str()))
        })
        .collect();
    let mut renamed_templates = old.templates.clone();
    for t in &mut renamed_templates {
        for (from, to) in &renames {
            t.front = rename_field_refs(&t.front, from, to);
            t.back = rename_field_refs(&t.back, from, to);
        }
    }
    new.templates = renamed_templates.clone();
    let mut template_map: Vec<Option<u32>> = (0..old.templates.len() as u32).map(Some).collect();
    if let Some(templates) = &edit.templates {
        new.templates.clear();
        template_map.clear();
        for t in templates {
            let src = t.from.as_deref().unwrap_or(&t.name);
            let idx = old.templates.iter().position(|o| o.name == src);
            if t.from.is_some() && idx.is_none() {
                return Err(invalid(format!("there is no template {src:?} to keep")));
            }
            let mut def = idx
                .map(|i| renamed_templates[i].clone())
                .unwrap_or(CardTemplate {
                    name: String::new(),
                    front: String::new(),
                    back: String::new(),
                    browser_front: String::new(),
                    browser_back: String::new(),
                    target_deck: None,
                });
            def.name = t.name.trim().to_owned();
            if let Some(front) = &t.front {
                def.front = front.clone();
            }
            if let Some(back) = &t.back {
                def.back = back.clone();
            }
            new.templates.push(def);
            template_map.push(idx.map(|i| i as u32));
        }
    }
    check_shape(old, &new, &field_map, &template_map)?;
    Ok((new, field_map, template_map))
}

/// `text` with every `{{…}}` reference to field `from` pointing at `to`:
/// `{{from}}`, `{{#from}}`, `{{/from}}`, `{{^from}}` and filtered ones like
/// `{{type:from}}` or `{{cloze:from}}`.
pub(crate) fn rename_field_refs(text: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let (prefix, name) = match inner.trim_start().chars().next() {
            Some(c @ ('#' | '/' | '^')) => {
                let at = inner.find(c).unwrap() + 1;
                (&inner[..at], &inner[at..])
            }
            _ => match inner.rfind(':') {
                Some(at) => (&inner[..at + 1], &inner[at + 1..]),
                None => ("", inner),
            },
        };
        out.push_str("{{");
        if name.trim() == from {
            out.push_str(prefix);
            out.push_str(to);
        } else {
            out.push_str(inner);
        }
        out.push_str("}}");
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Checks that need no database: names, map lengths and indices.
fn check_shape(
    old: &NoteType,
    new: &NoteType,
    field_map: &[Option<u32>],
    template_map: &[Option<u32>],
) -> AgentResult<()> {
    if new.kind != old.kind {
        return Err(invalid(
            "a note type's kind (standard or cloze) cannot change",
        ));
    }
    if new.name.trim().is_empty() {
        return Err(invalid("a note type needs a name"));
    }
    if new.fields.is_empty() {
        return Err(invalid("a note type needs at least one field"));
    }
    if new.templates.is_empty() {
        return Err(invalid("a note type needs at least one card template"));
    }
    if new.kind == NoteTypeKind::Cloze && new.templates.len() != 1 {
        return Err(invalid("a cloze note type has exactly one template"));
    }
    if field_map.len() != new.fields.len() || template_map.len() != new.templates.len() {
        return Err(invalid(
            "field_map and template_map need one entry per field and template",
        ));
    }
    let mut names = HashSet::new();
    for f in &new.fields {
        if f.name.is_empty()
            || f.name.contains(['{', '}', ':', '"'])
            || f.name.starts_with(['#', '/', '^'])
        {
            return Err(invalid(format!(
                "{:?} is not a valid field name (no braces, colons or quotes, and it cannot start with #, / or ^)",
                f.name
            )));
        }
        if !names.insert(f.name.to_lowercase()) {
            return Err(invalid(format!("two fields are named {:?}", f.name)));
        }
    }
    let mut names = HashSet::new();
    for t in &new.templates {
        if t.name.is_empty() {
            return Err(invalid("every card template needs a name"));
        }
        if !names.insert(t.name.to_lowercase()) {
            return Err(invalid(format!("two templates are named {:?}", t.name)));
        }
    }
    check_map(field_map, old.fields.len(), "field")?;
    check_map(template_map, old.templates.len(), "template")?;
    Ok(())
}

fn check_map(map: &[Option<u32>], old_len: usize, what: &str) -> AgentResult<()> {
    let mut seen = HashSet::new();
    for i in map.iter().flatten() {
        if *i as usize >= old_len {
            return Err(invalid(format!("no {what} {i} to keep")));
        }
        if !seen.insert(*i) {
            return Err(invalid(format!("{what} {i} is kept twice")));
        }
    }
    Ok(())
}

/// A note's field values after a field remap.
pub(crate) fn remap_fields(old: &[String], field_map: &[Option<u32>]) -> Vec<String> {
    field_map
        .iter()
        .map(|m| {
            m.and_then(|i| old.get(i as usize).cloned())
                .unwrap_or_default()
        })
        .collect()
}

/// Whether a field map leaves every note's values where they are.
pub(crate) fn fields_unchanged(field_map: &[Option<u32>], old_len: usize) -> bool {
    field_map.len() == old_len
        && field_map
            .iter()
            .enumerate()
            .all(|(i, m)| *m == Some(i as u32))
}

/// A one-line summary of a note type edit, for history and proposals.
pub(crate) fn describe_update(
    old: Option<&NoteType>,
    new: &NoteType,
    field_map: &[Option<u32>],
    template_map: &[Option<u32>],
) -> String {
    let Some(old) = old else {
        return format!("Edit note type {}", new.name);
    };
    let mut parts = Vec::new();
    if old.name != new.name {
        parts.push(format!("rename to {:?}", new.name));
    }
    let added_f = field_map.iter().filter(|m| m.is_none()).count();
    let removed_f = old.fields.len() - field_map.iter().flatten().count();
    let renamed_f = field_map
        .iter()
        .zip(&new.fields)
        .filter(|(m, f)| m.is_some_and(|i| old.fields[i as usize].name != f.name))
        .count();
    let moved_f = {
        let kept: Vec<u32> = field_map.iter().flatten().copied().collect();
        kept.windows(2).any(|w| w[0] > w[1])
    };
    let changed_f = new.fields.iter().zip(field_map).any(|(f, m)| {
        m.is_some_and(|i| {
            let o = &old.fields[i as usize];
            o.description != f.description || o.sticky != f.sticky
        })
    });
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    if added_f > 0 {
        parts.push(format!("add {}", count(added_f, "field")));
    }
    if removed_f > 0 {
        parts.push(format!("remove {}", count(removed_f, "field")));
    }
    if renamed_f > 0 {
        parts.push(format!("rename {}", count(renamed_f, "field")));
    }
    if moved_f {
        parts.push("reorder fields".into());
    }
    if changed_f {
        parts.push("field options".into());
    }
    let added_t = template_map.iter().filter(|m| m.is_none()).count();
    let removed_t = old.templates.len() - template_map.iter().flatten().count();
    if added_t > 0 {
        parts.push(format!("add {}", count(added_t, "card type")));
    }
    if removed_t > 0 {
        parts.push(format!("remove {}", count(removed_t, "card type")));
    }
    let edited_t = new.templates.iter().zip(template_map).any(|(t, m)| {
        m.is_some_and(|i| {
            let o = &old.templates[i as usize];
            o.front != t.front || o.back != t.back || o.name != t.name
        })
    });
    if edited_t {
        parts.push("edit templates".into());
    }
    if old.css != new.css {
        parts.push("edit styling".into());
    }
    if parts.is_empty() {
        parts.push("no visible change".into());
    }
    format!("Edit note type {}: {}", old.name, parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::rename_field_refs;

    #[test]
    fn renames_every_kind_of_reference() {
        let t = "{{Back}} {{#Back}}x{{/Back}} {{^Back}}{{/Back}} {{type:Back}} {{text:hint:Back}} {{Backs}} {{FrontSide}}";
        assert_eq!(
            rename_field_refs(t, "Back", "Meaning"),
            "{{Meaning}} {{#Meaning}}x{{/Meaning}} {{^Meaning}}{{/Meaning}} {{type:Meaning}} {{text:hint:Meaning}} {{Backs}} {{FrontSide}}"
        );
        assert_eq!(rename_field_refs("{{ unclosed", "a", "b"), "{{ unclosed");
    }
}
