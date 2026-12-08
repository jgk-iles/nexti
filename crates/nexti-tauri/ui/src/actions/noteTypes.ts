// The note type editor (screens/NoteTypes.tsx): fields, card templates and
// styling. Rendering, checks and saving live in Rust (src/note_types.rs);
// a save is a change you can undo from History.
import { call, invoke } from '../tauri';
import type { NoteTypeEdit, NoteTypePreview, NoteTypeRow, NoteTypeView } from '../types';

export const listNoteTypes = () => call<NoteTypeRow[]>('note_types_list');
export const getNoteType = (name: string) => call<NoteTypeView>('note_type_get', { name });
export const previewNoteType = (name: string, edit: NoteTypeEdit) =>
  invoke<NoteTypePreview>('note_type_preview', { name, edit });
export const saveNoteType = (name: string, edit: NoteTypeEdit) => call<string>('note_type_save', { name, edit });

/** The edit that changes nothing: every field and template continues itself. */
export function editFrom(v: NoteTypeView): NoteTypeEdit {
  return {
    name: v.name,
    fields: v.fields.map((f) => ({ name: f.name, from: f.name, description: f.description, sticky: f.sticky })),
    templates: v.templates.map((t) => ({ name: t.name, from: t.name, front: t.front, back: t.back })),
    css: v.css,
  };
}

/** A name not used yet, like "Field 3". */
export function freshName(base: string, taken: string[]): string {
  const lower = new Set(taken.map((t) => t.toLowerCase()));
  for (let i = taken.length + 1; ; i++) {
    const n = `${base} ${i}`;
    if (!lower.has(n.toLowerCase())) return n;
  }
}

/** Move item `i` of a list by `d` places. */
export function moved<T>(list: T[], i: number, d: number): T[] {
  const j = i + d;
  if (j < 0 || j >= list.length) return list;
  const out = [...list];
  [out[i], out[j]] = [out[j], out[i]];
  return out;
}
