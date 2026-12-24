//! Keeps the spacing between letters and words when a page is changed.
//!
//! A PDF can tell the reader to add a little room after every letter or every space
//! (the `Tc` and `Tw` settings), and files made by Word and by publishing tools lean
//! on this to square off their lines. When PDFium writes a changed page out again it
//! drops both settings, so every line that used them would close up or spread out,
//! including lines nobody touched. This module reads the settings from the file
//! before a page is changed, and writes them back into the file after it is saved.
//!
//! The two sides are matched by order: the things a page draws that carry these
//! settings (runs of text, and forms, which inherit them) come in the same order in
//! the file and in PDFium's list of the page's objects.

use std::path::Path;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, IncrementalDocument, LoadOptions, Object, ObjectId};

/// What kind of thing a slot is: a run of text, or a form (a drawing kept apart and
/// placed on the page, which takes the page's settings with it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Form,
}

/// One thing the page draws, with the room added after each letter and each space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub kind: Kind,
    pub letter: f32,
    pub word: f32,
}

/// The file as this module reads it.
pub struct Source(Document);

impl Source {
    /// Opens the file for reading its settings. None if it cannot be read this way,
    /// in which case pages are simply changed without this care.
    pub fn open(path: &Path, password: Option<&str>) -> Option<Source> {
        let loaded = match password {
            Some(password) => Document::load_with_options(path, LoadOptions::with_password(password)),
            None => Document::load(path),
        };
        loaded.ok().filter(|doc| !doc.is_encrypted()).map(Source)
    }

    /// The slots of a page, in drawing order, and for each run of text the numbers
    /// its font knows its letters by (None where the font numbers them in a way
    /// this module does not follow). None if the page's drawing instructions cannot
    /// be followed.
    pub fn slots(&self, page: u32) -> Option<(Vec<Slot>, Vec<Option<Vec<u32>>>)> {
        let page_id = *self.0.get_pages().get(&(page + 1))?;
        let mut walk = Walk::new(&self.0, page_id);
        walk.codes = Some(Vec::new());
        for id in self.0.get_page_contents(page_id) {
            let content = Content::decode(&self.0.get_object(id).ok()?.as_stream().ok()?.get_plain_content().ok()?).ok()?;
            for op in &content.operations {
                walk.step(op);
            }
        }
        let codes = walk.codes.take()?;
        Some((walk.slots, codes))
    }
}

/// How a font numbers its letters in the page's instructions.
#[derive(Clone, Copy, PartialEq)]
enum Numbering {
    /// One byte a letter.
    Single,
    /// Two bytes a letter, the number being the letter's place in the font.
    Double,
    /// Some other scheme.
    Other,
}

#[derive(Clone, Copy)]
struct State {
    letter: f32,
    word: f32,
    font: Option<Numbering>,
}

/// Follows a page's drawing instructions far enough to know the settings in force at
/// each slot.
struct Walk<'a> {
    doc: &'a Document,
    resources: Vec<&'a Dictionary>,
    state: State,
    saved: Vec<State>,
    slots: Vec<Slot>,
    /// Filled alongside `slots` when wanted: the letter numbers of each text slot.
    codes: Option<Vec<Option<Vec<u32>>>>,
}

impl<'a> Walk<'a> {
    fn new(doc: &'a Document, page_id: ObjectId) -> Self {
        let mut resources = Vec::new();
        if let Ok((own, ids)) = doc.get_page_resources(page_id) {
            resources.extend(own);
            resources.extend(ids.into_iter().filter_map(|id| doc.get_dictionary(id).ok()));
        }
        Walk { doc, resources, state: State { letter: 0.0, word: 0.0, font: None }, saved: Vec::new(), slots: Vec::new(), codes: None }
    }

    fn is_form(&self, name: &[u8]) -> bool {
        self.resources.iter().any(|resources| {
            let found = resources
                .get(b"XObject")
                .ok()
                .and_then(|o| self.doc.dereference(o).ok())
                .and_then(|(_, o)| o.as_dict().ok())
                .and_then(|all| all.get(name).ok())
                .and_then(|o| self.doc.dereference(o).ok())
                .and_then(|(_, o)| o.as_stream().ok());
            found.is_some_and(|stream| stream.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Form"))
        })
    }

    fn numbering(&self, name: &[u8]) -> Numbering {
        let font = self.resources.iter().find_map(|resources| {
            resources
                .get(b"Font")
                .ok()
                .and_then(|o| self.doc.dereference(o).ok())
                .and_then(|(_, o)| o.as_dict().ok())
                .and_then(|all| all.get(name).ok())
                .and_then(|o| self.doc.dereference(o).ok())
                .and_then(|(_, o)| o.as_dict().ok())
        });
        let Some(font) = font else { return Numbering::Other };
        if !font.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Type0") {
            return Numbering::Single;
        }
        match font.get(b"Encoding").and_then(Object::as_name) {
            Ok(b"Identity-H") | Ok(b"Identity-V") => Numbering::Double,
            _ => Numbering::Other,
        }
    }

    /// Takes one instruction. Returns the slot it draws, if it draws one.
    fn step(&mut self, op: &Operation) -> Option<Slot> {
        let number = |at: usize| op.operands.get(at).and_then(|o| o.as_float().ok());
        let shows = |o: &Object| matches!(o, Object::String(bytes, _) if !bytes.is_empty());
        let kind = match op.operator.as_str() {
            "q" => {
                self.saved.push(self.state);
                None
            }
            "Q" => {
                if let Some(state) = self.saved.pop() {
                    self.state = state;
                }
                None
            }
            "Tc" => {
                self.state.letter = number(0).unwrap_or(self.state.letter);
                None
            }
            "Tw" => {
                self.state.word = number(0).unwrap_or(self.state.word);
                None
            }
            "Tf" => {
                self.state.font = Some(op.operands.first().and_then(|o| o.as_name().ok()).map_or(Numbering::Other, |name| self.numbering(name)));
                None
            }
            "Tj" | "'" => (self.state.font.is_some() && op.operands.first().is_some_and(shows)).then_some(Kind::Text),
            "\"" => {
                self.state.word = number(0).unwrap_or(self.state.word);
                self.state.letter = number(1).unwrap_or(self.state.letter);
                (self.state.font.is_some() && op.operands.get(2).is_some_and(shows)).then_some(Kind::Text)
            }
            "TJ" => {
                let any = op.operands.first().and_then(|o| o.as_array().ok()).is_some_and(|parts| parts.iter().any(shows));
                (self.state.font.is_some() && any).then_some(Kind::Text)
            }
            "Do" => op.operands.first().and_then(|o| o.as_name().ok()).filter(|name| self.is_form(name)).map(|_| Kind::Form),
            _ => None,
        }?;
        let slot = Slot { kind, letter: self.state.letter, word: self.state.word };
        if let Some(codes) = &mut self.codes {
            let bytes: Vec<u8> = match op.operator.as_str() {
                "TJ" => op.operands.first().and_then(|o| o.as_array().ok()).into_iter().flatten().filter_map(|o| o.as_str().ok()).flatten().copied().collect(),
                "\"" => op.operands.get(2).and_then(|o| o.as_str().ok()).unwrap_or_default().to_vec(),
                "Tj" | "'" => op.operands.first().and_then(|o| o.as_str().ok()).unwrap_or_default().to_vec(),
                _ => Vec::new(),
            };
            codes.push(match (kind, self.state.font) {
                (Kind::Text, Some(Numbering::Single)) => Some(bytes.iter().map(|b| u32::from(*b)).collect()),
                (Kind::Text, Some(Numbering::Double)) if bytes.len() % 2 == 0 => Some(bytes.chunks(2).map(|pair| u32::from(pair[0]) << 8 | u32::from(pair[1])).collect()),
                _ => None,
            });
        }
        self.slots.push(slot);
        Some(slot)
    }
}

/// Works the wanted settings into a saved file: for each page given, the slots it
/// should have, in drawing order. Pages whose slots do not line up with what is in
/// the file are left as they are. The change is added to the end of the file, so
/// what is already written stays byte for byte. Returns the new file, or None if
/// nothing needed changing.
pub fn restore(path: &Path, password: Option<&str>, pages: &[(u32, Vec<Slot>)]) -> Result<Option<Vec<u8>>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let doc = match password {
        Some(password) => Document::load_mem_with_options(&bytes, LoadOptions::with_password(password)),
        None => Document::load_mem(&bytes),
    }
    .map_err(|e| e.to_string())?;
    let page_ids = doc.get_pages();
    let mut changed: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    for (page, wanted) in pages {
        let Some(page_id) = page_ids.get(&(page + 1)) else { continue };
        let Some(streams) = rewritten(&doc, *page_id, wanted) else { continue };
        // A stream that two pages share is only touched if nobody has changed it yet.
        if streams.iter().any(|(id, _)| changed.iter().any(|(other, _)| other == id)) {
            continue;
        }
        changed.extend(streams);
    }
    if changed.is_empty() {
        return Ok(None);
    }
    let mut update = IncrementalDocument::create_from(bytes, doc);
    for (id, content) in changed {
        update.opt_clone_object_to_new_document(id).map_err(|e| e.to_string())?;
        let stream = update.new_document.get_object_mut(id).and_then(Object::as_stream_mut).map_err(|e| e.to_string())?;
        stream.set_plain_content(content);
        let _ = stream.compress();
    }
    let mut out = Vec::new();
    update.save_to(&mut out).map_err(|e| e.to_string())?;
    Ok(Some(out))
}

/// A setting as it is written: without the noise a short number picks up when widened.
fn tidy(value: f32) -> f64 {
    (f64::from(value) * 100_000.0).round() / 100_000.0
}

/// The page's streams that need rewriting for its slots to carry the wanted settings,
/// with their new contents. None if the page does not line up with `wanted`.
fn rewritten(doc: &Document, page_id: ObjectId, wanted: &[Slot]) -> Option<Vec<(ObjectId, Vec<u8>)>> {
    let close = |a: f32, b: f32| (a - b).abs() < 0.00005;
    let mut walk = Walk::new(doc, page_id);
    let mut out = Vec::new();
    let mut at = 0;
    for id in doc.get_page_contents(page_id) {
        let content = Content::decode(&doc.get_object(id).ok()?.as_stream().ok()?.get_plain_content().ok()?).ok()?;
        let mut ops: Vec<Operation> = Vec::with_capacity(content.operations.len());
        let mut touched = false;
        for op in content.operations {
            // What the instruction would draw with, as the file stands.
            let before = walk.state;
            let Some(slot) = walk.step(&op) else {
                ops.push(op);
                continue;
            };
            let want = wanted.get(at)?;
            at += 1;
            if want.kind != slot.kind {
                return None;
            }
            // The `"` instruction sets both itself; any other takes what is in force.
            if op.operator != "\"" {
                if !close(before.letter, want.letter) {
                    ops.push(Operation::new("Tc", vec![Object::Real(tidy(want.letter))]));
                    walk.state.letter = want.letter;
                    touched = true;
                }
                if !close(before.word, want.word) {
                    ops.push(Operation::new("Tw", vec![Object::Real(tidy(want.word))]));
                    walk.state.word = want.word;
                    touched = true;
                }
            }
            ops.push(op);
        }
        if touched {
            out.push((id, Content { operations: ops }.encode().ok()?));
        }
    }
    (at == wanted.len()).then_some(out)
}
