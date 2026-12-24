//! Thin wrappers over the PDFium C API.
//!
//! The engine talks to PDFium through these types only. Each owns one PDFium handle and
//! releases it when dropped; all unsafe code in the crate lives in this file. Coordinates
//! here are raw PDF user space unless a function says otherwise.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::raw::{c_int, c_uchar, c_uint, c_ulong};
use std::path::Path;

use pdfium_render::prelude::*;

pub type Lib<'a> = &'a dyn PdfiumLibraryBindings;

// Values from PDFium's public headers.
const FPDF_ERR_FILE: c_ulong = 2;
const FPDF_ERR_FORMAT: c_ulong = 3;
const FPDF_ERR_PASSWORD: c_ulong = 4;
const FPDF_ERR_SECURITY: c_ulong = 5;
const FPDF_ANNOT: c_int = 0x01;
const FPDF_REVERSE_BYTE_ORDER: c_int = 0x10;
const FPDFBITMAP_GRAY: c_int = 1;
const FPDFBITMAP_BGR: c_int = 2;
const FPDFBITMAP_BGRX: c_int = 3;
const FPDFBITMAP_BGRA: c_int = 4;
const PAGEOBJ_IMAGE: c_int = 3;
const PAGEOBJ_PATH: c_int = 2;
pub const OBJECT_TEXT: c_int = 1;
pub const OBJECT_IMAGE: c_int = 3;
pub const OBJECT_FORM: c_int = 5;
const PDFACTION_GOTO: c_ulong = 1;
const PDFACTION_URI: c_ulong = 3;
const PDFDEST_VIEW_XYZ: c_ulong = 1;
const PDFDEST_VIEW_FITH: c_ulong = 3;
const PDFDEST_VIEW_FITR: c_ulong = 5;
const PDFDEST_VIEW_FITBH: c_ulong = 7;
const ANNOT_COLOR: FPDFANNOT_COLORTYPE = 0;
const ANNOT_INTERIOR_COLOR: FPDFANNOT_COLORTYPE = 1;
const ANNOT_FLAG_PRINT: c_int = 4;

pub const SUBTYPE_WIDGET: c_int = 20;
pub const FIELD_PUSHBUTTON: c_int = 1;
pub const FIELD_CHECKBOX: c_int = 2;
pub const FIELD_RADIO: c_int = 3;
pub const FIELD_COMBO: c_int = 4;
pub const FIELD_LIST: c_int = 5;
pub const FIELD_TEXT: c_int = 6;
pub const FIELD_SIGNATURE: c_int = 7;
pub const FIELD_FLAG_READONLY: c_int = 1 << 0;
pub const FIELD_FLAG_MULTILINE: c_int = 1 << 12;
pub const FIELD_FLAG_PASSWORD: c_int = 1 << 13;
pub const FIELD_FLAG_COMBO_EDIT: c_int = 1 << 18;
pub const FIELD_FLAG_MULTI_SELECT: c_int = 1 << 21;
pub const SUBTYPE_TEXT: c_int = 1;
pub const SUBTYPE_SQUARE: c_int = 5;
pub const SUBTYPE_CIRCLE: c_int = 6;
pub const SUBTYPE_HIGHLIGHT: c_int = 9;
pub const SUBTYPE_UNDERLINE: c_int = 10;
pub const SUBTYPE_SQUIGGLY: c_int = 11;
pub const SUBTYPE_STRIKEOUT: c_int = 12;
pub const SUBTYPE_STAMP: c_int = 13;
pub const SUBTYPE_INK: c_int = 15;

/// Why a document could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    File,
    Format,
    Password,
    Security,
    Other,
}

/// A rectangle in user space.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UserRect {
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
    pub top: f32,
}

impl UserRect {
    fn from_raw(r: &FS_RECTF) -> Self {
        UserRect {
            left: r.left.min(r.right),
            right: r.left.max(r.right),
            bottom: r.bottom.min(r.top),
            top: r.bottom.max(r.top),
        }
    }
    fn to_raw(self) -> FS_RECTF {
        FS_RECTF {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
}

fn zero_rect() -> FS_RECTF {
    FS_RECTF {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    }
}

// ---- strings ------------------------------------------------------------------------

/// Reads a UTF-16LE string from an API that fills a byte buffer and returns the byte
/// count it needs (terminator included).
fn utf16_out(mut fill: impl FnMut(*mut c_void, c_ulong) -> c_ulong) -> String {
    let needed = fill(std::ptr::null_mut(), 0) as usize;
    if needed < 2 {
        return String::new();
    }
    let mut units = vec![0u16; needed.div_ceil(2)];
    let written = fill(units.as_mut_ptr().cast(), (units.len() * 2) as c_ulong) as usize;
    units.truncate((written.min(needed) / 2).min(units.len()));
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16_lossy(&units.iter().map(|u| u16::from_le(*u)).collect::<Vec<_>>())
}

/// Encodes a string as the null-terminated UTF-16LE that PDFium expects.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16()
        .map(u16::to_le)
        .chain(std::iter::once(0))
        .collect()
}

// ---- documents ----------------------------------------------------------------------

struct FileSource {
    file: File,
}

unsafe extern "C" fn get_block(
    param: *mut c_void,
    position: c_ulong,
    buf: *mut c_uchar,
    size: c_ulong,
) -> c_int {
    if param.is_null() || buf.is_null() {
        return 0;
    }
    // SAFETY: `param` is the FileSource boxed by `Document::open`, which outlives the
    // PDFium document; PDFium guarantees `buf` holds `size` bytes.
    let source = unsafe { &mut *(param as *mut FileSource) };
    let out = unsafe { std::slice::from_raw_parts_mut(buf, size as usize) };
    let ok = source.file.seek(SeekFrom::Start(position as u64)).is_ok()
        && source.file.read_exact(out).is_ok();
    ok as c_int
}

#[repr(C)]
struct FileSink {
    // Must be first: PDFium hands this struct's address back to `write_block`.
    base: FPDF_FILEWRITE,
    file: File,
    failed: bool,
}

unsafe extern "C" fn write_block(
    this: *mut FPDF_FILEWRITE,
    data: *const c_void,
    size: c_ulong,
) -> c_int {
    if this.is_null() || data.is_null() {
        return 0;
    }
    // SAFETY: `this` points at the `base` field of a live FileSink (see `Document::save`).
    let sink = unsafe { &mut *(this as *mut FileSink) };
    let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) };
    if sink.file.write_all(bytes).is_err() {
        sink.failed = true;
        return 0;
    }
    1
}

pub struct Document<'a> {
    lib: Lib<'a>,
    handle: FPDF_DOCUMENT,
    // Kept alive for as long as PDFium may read from the file. A document made from
    // scratch has no file behind it.
    _file: Option<(Box<FPDF_FILEACCESS>, Box<FileSource>)>,
    /// PDFium's form machinery for this document; null when it has no fillable form.
    form: FPDF_FORMHANDLE,
    _form_info: Option<Box<FPDF_FORMFILLINFO>>,
}

// PDFium calls these while a form is being filled in. Nothing is on screen at that
// moment (the app redraws the page afterwards), so they have nothing to do.
unsafe extern "C" fn form_invalidate(
    _: *mut FPDF_FORMFILLINFO,
    _: FPDF_PAGE,
    _: f64,
    _: f64,
    _: f64,
    _: f64,
) {
}
unsafe extern "C" fn form_set_cursor(_: *mut FPDF_FORMFILLINFO, _: c_int) {}
unsafe extern "C" fn form_kill_timer(_: *mut FPDF_FORMFILLINFO, _: c_int) {}
unsafe extern "C" fn form_on_change(_: *mut FPDF_FORMFILLINFO) {}

impl<'a> Document<'a> {
    /// Opens a file. PDFium reads it on demand, so the file stays open until drop.
    pub fn open(lib: Lib<'a>, path: &Path, password: Option<&str>) -> Result<Self, OpenError> {
        let file = File::open(path).map_err(|_| OpenError::File)?;
        let len = file.metadata().map_err(|_| OpenError::File)?.len();
        let len = c_ulong::try_from(len).map_err(|_| OpenError::Other)?;
        let mut source = Box::new(FileSource { file });
        let mut access = Box::new(FPDF_FILEACCESS {
            m_FileLen: len,
            m_GetBlock: Some(get_block),
            m_Param: (&mut *source as *mut FileSource).cast(),
        });
        // SAFETY: both boxes live in the returned Document and so outlive the handle.
        let handle = unsafe { lib.FPDF_LoadCustomDocument(&mut *access, password) };
        if handle.is_null() {
            return Err(match unsafe { lib.FPDF_GetLastError() } {
                FPDF_ERR_FILE => OpenError::File,
                FPDF_ERR_FORMAT => OpenError::Format,
                FPDF_ERR_PASSWORD => OpenError::Password,
                FPDF_ERR_SECURITY => OpenError::Security,
                _ => OpenError::Other,
            });
        }
        let mut document = Document {
            lib,
            handle,
            _file: Some((access, source)),
            form: std::ptr::null_mut(),
            _form_info: None,
        };
        document.start_form();
        Ok(document)
    }

    /// A new document with no pages, to copy pages into.
    pub fn new_empty(lib: Lib<'a>) -> Option<Self> {
        let handle = unsafe { lib.FPDF_CreateNewDocument() };
        (!handle.is_null()).then_some(Document {
            lib,
            handle,
            _file: None,
            form: std::ptr::null_mut(),
            _form_info: None,
        })
    }

    /// Switches on PDFium's form machinery if the document has a fillable form.
    fn start_form(&mut self) {
        if unsafe { self.lib.FPDF_GetFormType(self.handle) } == 0 {
            return;
        }
        // The other callbacks stay empty; PDFium checks each before calling it. Timers
        // (used only to blink the text cursor) are among those left out.
        let mut info: Box<FPDF_FORMFILLINFO> = Box::new(unsafe { std::mem::zeroed() });
        info.version = 1;
        info.FFI_Invalidate = Some(form_invalidate);
        info.FFI_SetCursor = Some(form_set_cursor);
        info.FFI_KillTimer = Some(form_kill_timer);
        info.FFI_OnChange = Some(form_on_change);
        let form = unsafe {
            self.lib
                .FPDFDOC_InitFormFillEnvironment(self.handle, &mut *info)
        };
        if !form.is_null() {
            // The app marks fillable boxes itself, so PDFium's own tint is switched off.
            unsafe { self.lib.FPDF_RemoveFormFieldHighlight(form) };
            self.form = form;
            self._form_info = Some(info);
        }
    }

    pub fn has_form(&self) -> bool {
        !self.form.is_null()
    }

    /// Removes a page. Any `Page` loaded from this document must be dropped first.
    pub fn delete_page(&self, index: u32) {
        unsafe { self.lib.FPDFPage_Delete(self.handle, index as c_int) };
    }

    /// Moves pages so that they sit together, in the order given, starting at `to` in
    /// the resulting document.
    pub fn move_pages(&self, pages: &[u32], to: u32) -> bool {
        let indices: Vec<c_int> = pages.iter().map(|p| *p as c_int).collect();
        unsafe {
            self.lib.FPDF_MovePages(
                self.handle,
                indices.as_ptr(),
                indices.len() as c_ulong,
                to as c_int,
            ) != 0
        }
    }

    /// Copies pages of another document into this one, before page `at`.
    pub fn import_pages(&self, from: &Document, pages: &[u32], at: u32) -> bool {
        let indices: Vec<c_int> = pages.iter().map(|p| *p as c_int).collect();
        unsafe {
            self.lib.FPDF_ImportPagesByIndex(
                self.handle,
                from.handle,
                indices.as_ptr(),
                indices.len() as c_ulong,
                at as c_int,
            ) != 0
        }
    }

    pub fn page_count(&self) -> u32 {
        unsafe { self.lib.FPDF_GetPageCount(self.handle) }.max(0) as u32
    }

    /// Displayed size of a page in points (rotation applied), without loading it.
    pub fn page_size(&self, index: u32) -> Option<(f32, f32)> {
        let mut size = FS_SIZEF {
            width: 0.0,
            height: 0.0,
        };
        let ok = unsafe {
            self.lib
                .FPDF_GetPageSizeByIndexF(self.handle, index as c_int, &mut size)
        };
        (ok != 0).then_some((size.width, size.height))
    }

    pub fn load_page(&self, index: u32) -> Option<Page<'a>> {
        let handle = unsafe { self.lib.FPDF_LoadPage(self.handle, index as c_int) };
        if handle.is_null() {
            return None;
        }
        if !self.form.is_null() {
            unsafe { self.lib.FORM_OnAfterLoadPage(handle, self.form) };
        }
        Some(Page {
            lib: self.lib,
            handle,
            form: self.form,
        })
    }

    pub fn meta(&self, tag: &str) -> Option<String> {
        let value =
            utf16_out(|buf, len| unsafe { self.lib.FPDF_GetMetaText(self.handle, tag, buf, len) });
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }

    /// The permission bits from the file's security settings (all set when unprotected).
    pub fn permissions(&self) -> u32 {
        unsafe { self.lib.FPDF_GetDocPermissions(self.handle) as u32 }
    }

    pub fn page_label(&self, index: u32) -> Option<String> {
        let label = utf16_out(|buf, len| unsafe {
            self.lib
                .FPDF_GetPageLabel(self.handle, index as c_int, buf, len)
        });
        (!label.is_empty()).then_some(label)
    }

    pub fn first_bookmark(&self) -> Option<Bookmark> {
        self.bookmark(unsafe {
            self.lib
                .FPDFBookmark_GetFirstChild(self.handle, std::ptr::null_mut())
        })
    }

    pub fn first_child(&self, of: Bookmark) -> Option<Bookmark> {
        self.bookmark(unsafe { self.lib.FPDFBookmark_GetFirstChild(self.handle, of.0) })
    }

    pub fn next_sibling(&self, of: Bookmark) -> Option<Bookmark> {
        self.bookmark(unsafe { self.lib.FPDFBookmark_GetNextSibling(self.handle, of.0) })
    }

    fn bookmark(&self, handle: FPDF_BOOKMARK) -> Option<Bookmark> {
        (!handle.is_null()).then_some(Bookmark(handle))
    }

    pub fn bookmark_title(&self, bookmark: Bookmark) -> String {
        utf16_out(|buf, len| unsafe { self.lib.FPDFBookmark_GetTitle(bookmark.0, buf, len) })
    }

    pub fn bookmark_target(&self, bookmark: Bookmark) -> Target {
        let dest = unsafe { self.lib.FPDFBookmark_GetDest(self.handle, bookmark.0) };
        let action = unsafe { self.lib.FPDFBookmark_GetAction(bookmark.0) };
        self.resolve(dest, action)
    }

    /// Resolves a destination or action to a page, a raw user-space y, or a web address.
    fn resolve(&self, dest: FPDF_DEST, action: FPDF_ACTION) -> Target {
        if let Some(target) = self.dest_target(dest) {
            return target;
        }
        if action.is_null() {
            return Target::default();
        }
        match unsafe { self.lib.FPDFAction_GetType(action) } {
            PDFACTION_GOTO => {
                let dest = unsafe { self.lib.FPDFAction_GetDest(self.handle, action) };
                self.dest_target(dest).unwrap_or_default()
            }
            PDFACTION_URI => {
                let needed = unsafe {
                    self.lib
                        .FPDFAction_GetURIPath(self.handle, action, std::ptr::null_mut(), 0)
                } as usize;
                if needed < 2 {
                    return Target::default();
                }
                let mut bytes = vec![0u8; needed];
                unsafe {
                    self.lib.FPDFAction_GetURIPath(
                        self.handle,
                        action,
                        bytes.as_mut_ptr().cast(),
                        needed as c_ulong,
                    )
                };
                while bytes.last() == Some(&0) {
                    bytes.pop();
                }
                let uri = String::from_utf8_lossy(&bytes).into_owned();
                Target {
                    uri: (!uri.is_empty()).then_some(uri),
                    ..Target::default()
                }
            }
            _ => Target::default(),
        }
    }

    fn dest_target(&self, dest: FPDF_DEST) -> Option<Target> {
        if dest.is_null() {
            return None;
        }
        let page = unsafe { self.lib.FPDFDest_GetDestPageIndex(self.handle, dest) };
        if page < 0 {
            return None;
        }
        let mut count: c_ulong = 0;
        let mut params = [0f32; 4];
        let view = unsafe {
            self.lib
                .FPDFDest_GetView(dest, &mut count, params.as_mut_ptr())
        };
        let y = match view {
            PDFDEST_VIEW_XYZ => {
                let (mut has_x, mut has_y, mut has_zoom) = (0, 0, 0);
                let (mut x, mut y, mut zoom) = (0f32, 0f32, 0f32);
                let ok = unsafe {
                    self.lib.FPDFDest_GetLocationInPage(
                        dest,
                        &mut has_x,
                        &mut has_y,
                        &mut has_zoom,
                        &mut x,
                        &mut y,
                        &mut zoom,
                    )
                };
                (ok != 0 && has_y != 0).then_some(y)
            }
            PDFDEST_VIEW_FITH | PDFDEST_VIEW_FITBH if count >= 1 => Some(params[0]),
            PDFDEST_VIEW_FITR if count >= 4 => Some(params[3]),
            _ => None,
        };
        Some(Target {
            page: Some(page as u32),
            y,
            uri: None,
        })
    }

    /// Puts a font file (TrueType) into the document so text can be set in it.
    /// The returned handle stays valid until `close_font`.
    pub fn load_font(&self, data: &[u8]) -> Option<usize> {
        const FPDF_FONT_TRUETYPE: c_int = 2;
        let font = unsafe { self.lib.FPDFText_LoadFont(self.handle, data.as_ptr(), data.len() as c_uint, FPDF_FONT_TRUETYPE, 1) };
        (!font.is_null()).then_some(font as usize)
    }

    /// Lets go of objects that were detached from a page and will not be put back.
    pub fn destroy_objects(&self, objects: &[usize]) {
        for object in objects {
            unsafe { self.lib.FPDFPageObj_Destroy(*object as FPDF_PAGEOBJECT) };
        }
    }

    pub fn close_font(&self, font: usize) {
        unsafe { self.lib.FPDFFont_Close(font as FPDF_FONT) };
    }

    /// A new piece of text in the standard Helvetica font, not yet placed anywhere.
    pub fn new_text(&self, size: f32, text: &str) -> Option<TextObject<'a>> {
        let handle = unsafe {
            self.lib
                .FPDFPageObj_NewTextObj(self.handle, "Helvetica", size)
        };
        if handle.is_null() {
            return None;
        }
        let object = TextObject {
            lib: self.lib,
            handle,
        };
        let text = wide(text);
        (unsafe { self.lib.FPDFText_SetText(object.handle, text.as_ptr()) } != 0).then_some(object)
    }

    /// Writes the whole document, with every change made so far, to `file`.
    pub fn save(&self, file: File) -> Result<File, ()> {
        self.save_with(file, false)
    }

    /// True when the file is protected in any way.
    pub fn is_locked(&self) -> bool {
        unsafe { self.lib.FPDF_GetSecurityHandlerRevision(self.handle) >= 0 }
    }

    /// As `save`; with `unlocked` the copy is written without the file's protection.
    pub fn save_with(&self, file: File, unlocked: bool) -> Result<File, ()> {
        let mut sink = FileSink {
            base: FPDF_FILEWRITE {
                version: 1,
                WriteBlock: Some(write_block),
            },
            file,
            failed: false,
        };
        // SAFETY: `sink` lives across the call and `base` is its first field.
        let ok = unsafe { self.lib.FPDF_SaveAsCopy(self.handle, &mut sink.base, if unlocked { FPDF_REMOVE_SECURITY } else { 0 }) };
        if ok == 0 || sink.failed {
            return Err(());
        }
        Ok(sink.file)
    }
}

/// PDFium's save flag for leaving a file's protection out of the copy.
const FPDF_REMOVE_SECURITY: FPDF_DWORD = 3;

impl Drop for Document<'_> {
    fn drop(&mut self) {
        if !self.form.is_null() {
            unsafe { self.lib.FPDFDOC_ExitFormFillEnvironment(self.form) };
        }
        unsafe { self.lib.FPDF_CloseDocument(self.handle) };
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Bookmark(FPDF_BOOKMARK);

/// Where a link or bookmark leads.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub page: Option<u32>,
    /// Vertical position on the target page in raw user space.
    pub y: Option<f32>,
    pub uri: Option<String>,
}

/// A run of text that belongs to nothing yet. Dropping it frees it; `Annot::append`
/// hands it over to an annotation instead.
pub struct TextObject<'a> {
    lib: Lib<'a>,
    handle: FPDF_PAGEOBJECT,
}

impl TextObject<'_> {
    /// Width of the text as it will be drawn, in points.
    pub fn width(&self) -> f32 {
        let (mut left, mut bottom, mut right, mut top) = (0f32, 0f32, 0f32, 0f32);
        let ok = unsafe {
            self.lib.FPDFPageObj_GetBounds(
                self.handle,
                &mut left,
                &mut bottom,
                &mut right,
                &mut top,
            )
        };
        if ok != 0 {
            right.max(0.0)
        } else {
            0.0
        }
    }

    pub fn set_fill(&self, rgba: [u8; 4]) -> bool {
        unsafe {
            self.lib.FPDFPageObj_SetFillColor(
                self.handle,
                rgba[0] as c_uint,
                rgba[1] as c_uint,
                rgba[2] as c_uint,
                rgba[3] as c_uint,
            ) != 0
        }
    }

    /// Places the text: `m` maps its own space (baseline start at the origin) to user space.
    pub fn transform(&self, m: [f32; 6]) {
        unsafe {
            self.lib.FPDFPageObj_Transform(
                self.handle,
                m[0].into(),
                m[1].into(),
                m[2].into(),
                m[3].into(),
                m[4].into(),
                m[5].into(),
            )
        };
    }
}

impl Drop for TextObject<'_> {
    fn drop(&mut self) {
        unsafe { self.lib.FPDFPageObj_Destroy(self.handle) };
    }
}

// ---- pages --------------------------------------------------------------------------

pub struct Page<'a> {
    lib: Lib<'a>,
    handle: FPDF_PAGE,
    /// The document's form machinery, or null.
    form: FPDF_FORMHANDLE,
}

/// One character and how it is set, in user space.
pub struct StyledChar {
    pub ch: char,
    /// Added by PDFium (a line break or an inferred space); it has no box.
    pub generated: bool,
    pub rect: UserRect,
    /// Where the character sits on its baseline.
    pub origin: (f32, f32),
    pub size: f32,
    /// 400 is regular and 700 bold; -1 when the font does not say.
    pub weight: c_int,
    /// Font descriptor flags from the PDF: 1 fixed pitch, 2 serif, 64 italic, 262144 force bold.
    pub flags: c_int,
    pub font: String,
    pub color: [u8; 3],
    /// Rotation of the character in radians; 0 for ordinary upright text.
    pub angle: f32,
}

/// Fonts often draw the no-break space with the space's own shape, and the soft hyphen
/// with the hyphen's, and files then report the rarer character for both. Read as the
/// plain ones, so searching, copying and editing see what a person typed.
fn plain_code(code: u32) -> u32 {
    match code {
        0x00A0 => 0x20,
        0x00AD => 0x2D,
        other => other,
    }
}

/// The text drawn by one text object of the page: usually a line, a word or a fragment.
pub struct TextPiece {
    /// PDFium's handle for the object, valid while the page stays loaded and unedited.
    pub object: usize,
    /// False for text inside a nested group, which cannot be taken out of the page here.
    pub top_level: bool,
    /// The text as read, with the spaces PDFium infers between words set apart.
    pub text: String,
    /// Only the characters the object really draws.
    pub drawn: String,
    /// Box around the characters, in user space.
    pub rect: UserRect,
    /// Start of the baseline.
    pub origin: (f32, f32),
    /// Size as seen on the page.
    pub size: f32,
    /// Size as stored, before the object's matrix scales it.
    pub nominal: f32,
    pub matrix: [f32; 6],
    pub font: String,
    /// Bytes of font program stored in the file; with the name, this tells fonts apart.
    pub font_bytes: usize,
    pub embedded: bool,
    pub flags: c_int,
    pub weight: c_int,
    pub color: [u8; 3],
    /// Drawn with no ink: the hidden text layer of a scanned page.
    pub invisible: bool,
    /// Width of the outline drawn round each letter to thicken it, 0 for none: how
    /// bold is made from a font that has no bold of its own.
    pub stroke: f32,
}

/// One character as drawn on the page.
pub struct TextChar {
    /// The text object that draws it.
    pub object: usize,
    pub ch: char,
    /// Its box, in user space.
    pub rect: UserRect,
    /// Where it stands on its baseline.
    pub origin: (f32, f32),
}

/// Which font new text is set in.
pub enum FontSource {
    /// The font of an existing text object on the page.
    SameAs(usize),
    /// A font put into the document with `Document::load_font`.
    Loaded(usize),
}

/// One control of a fillable form, as PDFium describes it.
pub struct Widget {
    pub kind: c_int,
    pub flags: c_int,
    pub name: String,
    pub label: String,
    pub value: String,
    pub checked: bool,
    /// Each choice of a drop-down or list, and whether it is picked.
    pub options: Vec<(String, bool)>,
    pub rect: UserRect,
}

impl<'a> Page<'a> {
    /// Displayed size in points.
    pub fn size(&self) -> (f32, f32) {
        unsafe {
            (
                self.lib.FPDF_GetPageWidthF(self.handle),
                self.lib.FPDF_GetPageHeightF(self.handle),
            )
        }
    }

    /// Clockwise quarter turns applied when the page is shown.
    pub fn turns(&self) -> u8 {
        (unsafe { self.lib.FPDFPage_GetRotation(self.handle) }.rem_euclid(4)) as u8
    }

    /// Sets how the page is turned when shown, in clockwise quarter turns.
    pub fn set_turns(&self, turns: u8) {
        unsafe {
            self.lib
                .FPDFPage_SetRotation(self.handle, c_int::from(turns % 4))
        };
    }

    /// The visible page box in user space.
    pub fn bounding_box(&self) -> Option<UserRect> {
        let mut rect = zero_rect();
        let ok = unsafe { self.lib.FPDF_GetPageBoundingBox(self.handle, &mut rect) };
        (ok != 0).then(|| UserRect::from_raw(&rect))
    }

    /// Draws part of the page into a new RGBA buffer of `w` by `h` pixels. `scale` is
    /// pixels per point and (`dx`, `dy`) moves the page's top-left corner, in pixels.
    pub fn render(&self, w: i32, h: i32, scale: f32, dx: f32, dy: f32) -> Option<Vec<u8>> {
        self.render_with(w, h, scale, dx, dy, true)
    }

    /// Draws only what the page itself holds: no annotations and no form controls.
    pub fn render_content(&self, w: i32, h: i32, scale: f32) -> Option<Vec<u8>> {
        self.render_with(w, h, scale, 0.0, 0.0, false)
    }

    /// Marks every object as changed, so the whole page is written out again by
    /// `generate_content`, as it would be after any edit.
    pub fn touch_all(&self) {
        let lib = self.lib;
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        for i in 0..count {
            let object = unsafe { lib.FPDFPage_GetObject(self.handle, i) };
            let mut m = FS_MATRIX { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
            if !object.is_null() && unsafe { lib.FPDFPageObj_GetMatrix(object, &mut m) } != 0 {
                unsafe { lib.FPDFPageObj_SetMatrix(object, &m) };
            }
        }
    }

    fn render_with(&self, w: i32, h: i32, scale: f32, dx: f32, dy: f32, extras: bool) -> Option<Vec<u8>> {
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        // SAFETY: the bitmap borrows `pixels`, which outlives it.
        let bitmap = unsafe {
            self.lib
                .FPDFBitmap_CreateEx(w, h, FPDFBITMAP_BGRA, pixels.as_mut_ptr().cast(), w * 4)
        };
        if bitmap.is_null() {
            return None;
        }
        let matrix = FS_MATRIX {
            a: scale,
            b: 0.0,
            c: 0.0,
            d: scale,
            e: dx,
            f: dy,
        };
        let clip = FS_RECTF {
            left: 0.0,
            top: 0.0,
            right: w as f32,
            bottom: h as f32,
        };
        unsafe {
            self.lib
                .FPDFBitmap_FillRect(bitmap, 0, 0, w, h, 0xFFFF_FFFF);
            // Annotations are drawn from their saved appearance. Reverse byte order gives
            // RGBA directly, so no per-pixel conversion is needed afterwards.
            self.lib.FPDF_RenderPageBitmapWithMatrix(
                bitmap,
                self.handle,
                &matrix,
                &clip,
                if extras { FPDF_ANNOT | FPDF_REVERSE_BYTE_ORDER } else { FPDF_REVERSE_BYTE_ORDER },
            );
            if extras && !self.form.is_null() {
                // Form controls are drawn by the form machinery, on top of the page.
                let (pw, ph) = self.size();
                self.lib.FPDF_FFLDraw(
                    self.form,
                    bitmap,
                    self.handle,
                    dx.round() as c_int,
                    dy.round() as c_int,
                    (pw * scale).round() as c_int,
                    (ph * scale).round() as c_int,
                    0,
                    FPDF_ANNOT | FPDF_REVERSE_BYTE_ORDER,
                );
            }
            self.lib.FPDFBitmap_Destroy(bitmap);
        }
        Some(pixels)
    }

    /// Every character on the page with its box in user space. Characters PDFium
    /// generated itself (line breaks, inferred spaces) get an empty box.
    pub fn chars(&self) -> Option<Vec<(char, UserRect)>> {
        let text = unsafe { self.lib.FPDFText_LoadPage(self.handle) };
        if text.is_null() {
            return None;
        }
        let count = unsafe { self.lib.FPDFText_CountChars(text) }.max(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let code = unsafe { self.lib.FPDFText_GetUnicode(text, i) };
            let code = plain_code(code as u32);
            let ch = char::from_u32(code as u32)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{FFFD}');
            let mut rect = zero_rect();
            let ok = unsafe { self.lib.FPDFText_GetLooseCharBox(text, i, &mut rect) };
            let rect = if ok != 0 {
                UserRect::from_raw(&rect)
            } else {
                UserRect::default()
            };
            out.push((ch, rect));
        }
        unsafe { self.lib.FPDFText_ClosePage(text) };
        Some(out)
    }

    /// Every character with how it is set: font, size, weight, slant and colour.
    /// Used to rebuild the page as an editable document.
    pub fn styled_chars(&self) -> Option<Vec<StyledChar>> {
        let text = unsafe { self.lib.FPDFText_LoadPage(self.handle) };
        if text.is_null() {
            return None;
        }
        let lib = self.lib;
        let count = unsafe { lib.FPDFText_CountChars(text) }.max(0);
        let mut out = Vec::with_capacity(count as usize);
        // Neighbouring characters nearly always share a font, so its name is read once per run.
        let mut last_font: Option<(String, c_int, c_int, u32)> = None;
        for i in 0..count {
            let code = unsafe { lib.FPDFText_GetUnicode(text, i) };
            let code = plain_code(code as u32);
            let ch = char::from_u32(code as u32)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{FFFD}');
            let generated = unsafe { lib.FPDFText_IsGenerated(text, i) } == 1;
            let mut rect = zero_rect();
            let ok = unsafe { lib.FPDFText_GetLooseCharBox(text, i, &mut rect) };
            let rect = if ok != 0 {
                UserRect::from_raw(&rect)
            } else {
                UserRect::default()
            };
            let (mut ox, mut oy) = (0.0f64, 0.0f64);
            unsafe { lib.FPDFText_GetCharOrigin(text, i, &mut ox, &mut oy) };
            // The nominal size is often 1 with the real size carried by the text matrix,
            // so the two are multiplied to get what is seen on the page.
            let nominal = unsafe { lib.FPDFText_GetFontSize(text, i) } as f32;
            let mut matrix = FS_MATRIX {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                e: 0.0,
                f: 0.0,
            };
            let has_matrix = unsafe { lib.FPDFText_GetMatrix(text, i, &mut matrix) } != 0;
            let stretch = if has_matrix {
                (matrix.c * matrix.c + matrix.d * matrix.d).sqrt()
            } else {
                1.0
            };
            let size = if stretch > 0.0 {
                nominal * stretch
            } else {
                nominal
            };
            let weight = unsafe { lib.FPDFText_GetFontWeight(text, i) };
            let mut flags: c_int = 0;
            let name_len =
                unsafe { lib.FPDFText_GetFontInfo(text, i, std::ptr::null_mut(), 0, &mut flags) };
            let key = (weight, flags, name_len as u32);
            let font = match &last_font {
                Some((name, w, f, n)) if (*w, *f, *n) == key => name.clone(),
                _ => {
                    let mut buf = vec![0u8; name_len as usize];
                    if name_len > 0 {
                        unsafe {
                            lib.FPDFText_GetFontInfo(
                                text,
                                i,
                                buf.as_mut_ptr().cast(),
                                name_len,
                                &mut flags,
                            )
                        };
                    }
                    let name = String::from_utf8_lossy(&buf)
                        .trim_end_matches('\0')
                        .to_owned();
                    last_font = Some((name.clone(), weight, flags, name_len as u32));
                    name
                }
            };
            let (mut r, mut g, mut b, mut a): (c_uint, c_uint, c_uint, c_uint) = (0, 0, 0, 255);
            unsafe { lib.FPDFText_GetFillColor(text, i, &mut r, &mut g, &mut b, &mut a) };
            let angle = unsafe { lib.FPDFText_GetCharAngle(text, i) };
            out.push(StyledChar {
                ch,
                generated,
                rect,
                origin: (ox as f32, oy as f32),
                size,
                weight,
                flags,
                font,
                color: [r as u8, g as u8, b as u8],
                angle,
            });
        }
        unsafe { lib.FPDFText_ClosePage(text) };
        Some(out)
    }

    /// The page's text, object by object, in reading order.
    pub fn text_pieces(&self) -> Vec<TextPiece> {
        let lib = self.lib;
        let text = unsafe { lib.FPDFText_LoadPage(self.handle) };
        if text.is_null() {
            return Vec::new();
        }
        let top: std::collections::HashSet<usize> = (0..unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0))
            .map(|i| unsafe { lib.FPDFPage_GetObject(self.handle, i) } as usize)
            .collect();
        let mut pieces: Vec<TextPiece> = Vec::new();
        // A space PDFium inferred counts only if more of the same object follows it.
        let mut pending_space = false;
        let count = unsafe { lib.FPDFText_CountChars(text) }.max(0);
        for i in 0..count {
            let object = unsafe { lib.FPDFText_GetTextObject(text, i) };
            let code = unsafe { lib.FPDFText_GetUnicode(text, i) };
            let code = plain_code(code as u32);
            let ch = char::from_u32(code as u32).filter(|c| *c != '\0').unwrap_or('\u{FFFD}');
            if object.is_null() {
                // A space PDFium inferred between words belongs to the piece before it.
                pending_space |= ch == ' ';
                continue;
            }
            let mut raw = zero_rect();
            let boxed = unsafe { lib.FPDFText_GetLooseCharBox(text, i, &mut raw) } != 0;
            let rect = UserRect::from_raw(&raw);
            if let Some(last) = pieces.last_mut().filter(|p| p.object == object as usize) {
                if std::mem::take(&mut pending_space) {
                    last.text.push(' ');
                }
                last.text.push(ch);
                last.drawn.push(ch);
                if boxed && (rect.right > rect.left || rect.top > rect.bottom) {
                    last.rect = UserRect {
                        left: last.rect.left.min(rect.left),
                        bottom: last.rect.bottom.min(rect.bottom),
                        right: last.rect.right.max(rect.right),
                        top: last.rect.top.max(rect.top),
                    };
                }
                continue;
            }
            pending_space = false;
            let (mut ox, mut oy) = (0.0f64, 0.0f64);
            unsafe { lib.FPDFText_GetCharOrigin(text, i, &mut ox, &mut oy) };
            let mut nominal: f32 = 0.0;
            unsafe { lib.FPDFTextObj_GetFontSize(object, &mut nominal) };
            let mut m = FS_MATRIX { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
            unsafe { lib.FPDFPageObj_GetMatrix(object, &mut m) };
            // How tall the matrix makes the letters, measured square to the baseline, so
            // letters that lean (a made-up italic) are not counted as larger.
            let along = (m.a * m.a + m.b * m.b).sqrt();
            let stretch = if along > 0.0 { (m.a * m.d - m.b * m.c).abs() / along } else { (m.c * m.c + m.d * m.d).sqrt() };
            let font = unsafe { lib.FPDFTextObj_GetFont(object) };
            let mut name = vec![0u8; 256];
            let len = unsafe { lib.FPDFFont_GetBaseFontName(font, name.as_mut_ptr().cast(), name.len()) };
            name.truncate(len.min(256));
            let mut font_bytes: usize = 0;
            unsafe { lib.FPDFFont_GetFontData(font, std::ptr::null_mut(), 0, &mut font_bytes) };
            let (mut r, mut g, mut b, mut a): (c_uint, c_uint, c_uint, c_uint) = (0, 0, 0, 255);
            unsafe { lib.FPDFPageObj_GetFillColor(object, &mut r, &mut g, &mut b, &mut a) };
            const RENDER_INVISIBLE: i32 = 3;
            let mode = unsafe { lib.FPDFTextObj_GetTextRenderMode(object) } as i32;
            pieces.push(TextPiece {
                object: object as usize,
                top_level: top.contains(&(object as usize)),
                text: ch.to_string(),
                drawn: ch.to_string(),
                rect,
                origin: (ox as f32, oy as f32),
                size: if stretch > 0.0 { nominal * stretch } else { nominal },
                nominal,
                matrix: [m.a, m.b, m.c, m.d, m.e, m.f],
                font: String::from_utf8_lossy(&name).trim_end_matches('\0').to_owned(),
                font_bytes,
                embedded: unsafe { lib.FPDFFont_GetIsEmbedded(font) } == 1,
                flags: unsafe { lib.FPDFFont_GetFlags(font) },
                weight: unsafe { lib.FPDFFont_GetWeight(font) },
                color: [r as u8, g as u8, b as u8],
                invisible: mode == RENDER_INVISIBLE,
                stroke: {
                    const RENDER_FILL_STROKE: i32 = 2;
                    let mut width = 0.0f32;
                    if mode == RENDER_FILL_STROKE {
                        unsafe { lib.FPDFPageObj_GetStrokeWidth(object, &mut width) };
                    }
                    width.max(0.0)
                },
            });
        }
        unsafe { lib.FPDFText_ClosePage(text) };
        pieces
    }

    /// Sets new text on the page. `matrix` places it; `nominal` is its size before the
    /// matrix. It takes the place of `before` in the page's drawing order (so it stays in
    /// front of or behind the same things and reads in the same order), or goes on top.
    /// Returns the new object, or None if it could not be made.
    /// A `stroke` above 0 thickens the letters with an outline of that width.
    #[allow(clippy::too_many_arguments)]
    pub fn make_text(&self, doc: &Document<'a>, font: &FontSource, nominal: f32, matrix: [f32; 6], color: [u8; 3], stroke: f32, text: &str, before: Option<usize>) -> Option<usize> {
        self.make_text_from(doc, font, nominal, matrix, color, stroke, Ok(text), before)
    }

    /// As `make_text`, but the letters are given as the numbers the font itself knows
    /// them by, which picks exactly the shapes an existing object used.
    #[allow(clippy::too_many_arguments)]
    pub fn make_text_of_codes(&self, doc: &Document<'a>, font: &FontSource, nominal: f32, matrix: [f32; 6], color: [u8; 3], stroke: f32, codes: &[u32], before: Option<usize>) -> Option<usize> {
        self.make_text_from(doc, font, nominal, matrix, color, stroke, Err(codes), before)
    }

    #[allow(clippy::too_many_arguments)]
    fn make_text_from(&self, doc: &Document<'a>, font: &FontSource, nominal: f32, matrix: [f32; 6], color: [u8; 3], stroke: f32, content: std::result::Result<&str, &[u32]>, before: Option<usize>) -> Option<usize> {
        let lib = self.lib;
        let font = match font {
            FontSource::SameAs(object) => unsafe { lib.FPDFTextObj_GetFont(*object as FPDF_PAGEOBJECT) },
            FontSource::Loaded(font) => *font as FPDF_FONT,
        };
        if font.is_null() {
            return None;
        }
        let made = unsafe { lib.FPDFPageObj_CreateTextObj(doc.handle, font, nominal) };
        if made.is_null() {
            return None;
        }
        let m = FS_MATRIX { a: matrix[0], b: matrix[1], c: matrix[2], d: matrix[3], e: matrix[4], f: matrix[5] };
        let set = match content {
            Ok(text) => {
                let wide_text = wide(text);
                unsafe { lib.FPDFText_SetText(made, wide_text.as_ptr()) != 0 }
            }
            Err(codes) => {
                let codes: Vec<c_uint> = codes.iter().map(|code| *code as c_uint).collect();
                unsafe { lib.FPDFText_SetCharcodes(made, codes.as_ptr(), codes.len()) != 0 }
            }
        };
        let ok = set
            && unsafe {
                lib.FPDFPageObj_SetMatrix(made, &m) != 0
                    && lib.FPDFPageObj_SetFillColor(made, c_uint::from(color[0]), c_uint::from(color[1]), c_uint::from(color[2]), 255) != 0
            };
        if !ok {
            unsafe { lib.FPDFPageObj_Destroy(made) };
            return None;
        }
        if stroke > 0.0 {
            const RENDER_FILL_STROKE: i32 = 2;
            unsafe {
                lib.FPDFPageObj_SetStrokeColor(made, c_uint::from(color[0]), c_uint::from(color[1]), c_uint::from(color[2]), 255);
                lib.FPDFPageObj_SetStrokeWidth(made, stroke);
                lib.FPDFTextObj_SetTextRenderMode(made, RENDER_FILL_STROKE as _);
            }
        }
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        let place = before.and_then(|first| (0..count).find(|i| unsafe { lib.FPDFPage_GetObject(self.handle, *i) } as usize == first));
        let placed = place.is_some_and(|index| unsafe { lib.FPDFPage_InsertObjectAtIndex(self.handle, made, index as usize) } != 0);
        if !placed {
            unsafe { lib.FPDFPage_InsertObject(self.handle, made) };
        }
        Some(made as usize)
    }

    /// Where an object stands in the page's drawing order.
    pub fn object_index(&self, object: usize) -> Option<usize> {
        let count = unsafe { self.lib.FPDFPage_CountObjects(self.handle) }.max(0);
        (0..count).find(|i| unsafe { self.lib.FPDFPage_GetObject(self.handle, *i) } as usize == object).map(|i| i as usize)
    }

    /// Takes objects off the page but keeps them, so they can be put back (`attach_object`)
    /// or let go of (`Document::destroy_objects`).
    pub fn detach_objects(&self, objects: &[usize]) {
        for object in objects {
            unsafe { self.lib.FPDFPage_RemoveObject(self.handle, *object as FPDF_PAGEOBJECT) };
        }
    }

    /// Puts a detached object back at a place in the drawing order.
    pub fn attach_object(&self, object: usize, index: usize) {
        let object = object as FPDF_PAGEOBJECT;
        if unsafe { self.lib.FPDFPage_InsertObjectAtIndex(self.handle, object, index) } == 0 {
            unsafe { self.lib.FPDFPage_InsertObject(self.handle, object) };
        }
    }

    /// Takes objects off the page for good.
    pub fn remove_objects(&self, objects: &[usize]) {
        for object in objects.iter().filter(|object| **object != 0) {
            let object = *object as FPDF_PAGEOBJECT;
            unsafe {
                if self.lib.FPDFPage_RemoveObject(self.handle, object) != 0 {
                    self.lib.FPDFPageObj_Destroy(object);
                }
            }
        }
    }

    /// Every character drawn on the page, with the object that draws it. Spaces that
    /// PDFium only inferred are left out: nothing draws them.
    pub fn text_chars(&self) -> Vec<TextChar> {
        let lib = self.lib;
        let text = unsafe { lib.FPDFText_LoadPage(self.handle) };
        if text.is_null() {
            return Vec::new();
        }
        let count = unsafe { lib.FPDFText_CountChars(text) }.max(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let object = unsafe { lib.FPDFText_GetTextObject(text, i) };
            if object.is_null() {
                continue;
            }
            let code = unsafe { lib.FPDFText_GetUnicode(text, i) };
            let code = plain_code(code as u32);
            let mut raw = zero_rect();
            unsafe { lib.FPDFText_GetLooseCharBox(text, i, &mut raw) };
            let (mut ox, mut oy) = (0.0f64, 0.0f64);
            unsafe { lib.FPDFText_GetCharOrigin(text, i, &mut ox, &mut oy) };
            out.push(TextChar { object: object as usize, ch: char::from_u32(code).filter(|c| *c != '\0').unwrap_or('\u{FFFD}'), rect: UserRect::from_raw(&raw), origin: (ox as f32, oy as f32) });
        }
        unsafe { lib.FPDFText_ClosePage(text) };
        out
    }

    /// The kind of every object on the page, in drawing order.
    pub fn object_kinds(&self) -> Vec<(usize, c_int)> {
        let lib = self.lib;
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        (0..count)
            .map(|i| unsafe { lib.FPDFPage_GetObject(self.handle, i) })
            .filter(|object| !object.is_null())
            .map(|object| (object as usize, unsafe { lib.FPDFPageObj_GetType(object) }))
            .collect()
    }

    /// The page's own objects, in drawing order: each with its kind and the box it covers.
    pub fn objects(&self) -> Vec<(usize, c_int, UserRect)> {
        let lib = self.lib;
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        (0..count)
            .filter_map(|i| {
                let object = unsafe { lib.FPDFPage_GetObject(self.handle, i) };
                let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                (!object.is_null() && unsafe { lib.FPDFPageObj_GetBounds(object, &mut l, &mut b, &mut r, &mut t) } != 0)
                    .then(|| (object as usize, unsafe { lib.FPDFPageObj_GetType(object) }, UserRect { left: l, bottom: b, right: r, top: t }))
            })
            .collect()
    }

    /// Stops the page's upright text from being drawn, so a render shows only what is
    /// not text: pictures, drawings, rules and shading. Text set at an angle is left,
    /// since it is not carried over as words, and so is text in the fonts named in
    /// `keep` (names without a subset tag). Only for a throwaway copy of a document:
    /// the page is left changed.
    pub fn hide_upright_text(&self, keep: &[String]) {
        const PAGEOBJ_TEXT: c_int = 1;
        const PAGEOBJ_FORM: c_int = 5;
        const RENDER_INVISIBLE: i32 = 3;
        fn upright(lib: &dyn PdfiumLibraryBindings, object: FPDF_PAGEOBJECT) -> bool {
            let mut m = FS_MATRIX { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
            if unsafe { lib.FPDFPageObj_GetMatrix(object, &mut m) } == 0 {
                return true;
            }
            m.b.atan2(m.a).abs() < 0.1
        }
        fn kept(lib: &dyn PdfiumLibraryBindings, object: FPDF_PAGEOBJECT, keep: &[String]) -> bool {
            if keep.is_empty() {
                return false;
            }
            let font = unsafe { lib.FPDFTextObj_GetFont(object) };
            if font.is_null() {
                return false;
            }
            let mut name = [0u8; 256];
            let len = unsafe { lib.FPDFFont_GetBaseFontName(font, name.as_mut_ptr().cast(), name.len()) };
            let name = String::from_utf8_lossy(&name[..len.min(name.len())]);
            let name = crate::convert::exact::plain_font_name(name.trim_end_matches('\0'));
            keep.iter().any(|k| k == name)
        }
        fn walk(lib: &dyn PdfiumLibraryBindings, object: FPDF_PAGEOBJECT, keep: &[String], depth: u32) {
            if object.is_null() || depth > 8 {
                return;
            }
            match unsafe { lib.FPDFPageObj_GetType(object) } {
                PAGEOBJ_TEXT => {
                    if upright(lib, object) && !kept(lib, object, keep) {
                        unsafe { lib.FPDFTextObj_SetTextRenderMode(object, RENDER_INVISIBLE as _) };
                    }
                }
                PAGEOBJ_FORM => {
                    if upright(lib, object) {
                        let count = unsafe { lib.FPDFFormObj_CountObjects(object) }.max(0);
                        for i in 0..count {
                            walk(lib, unsafe { lib.FPDFFormObj_GetObject(object, i as _) }, keep, depth + 1);
                        }
                    }
                }
                _ => {}
            }
        }
        let lib = self.lib;
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        for i in 0..count {
            walk(lib, unsafe { lib.FPDFPage_GetObject(self.handle, i) }, keep, 0);
        }
    }

    /// Makes a text object draw with no ink, as the words read off a scan are kept.
    pub fn set_invisible(&self, object: usize) {
        const RENDER_INVISIBLE: i32 = 3;
        unsafe { self.lib.FPDFTextObj_SetTextRenderMode(object as FPDF_PAGEOBJECT, RENDER_INVISIBLE as _) };
    }

    /// Makes a picture object from rows of pixels, `stride` bytes to a row, laid on
    /// the page by `matrix`. It is not yet on the page.
    fn new_picture(&self, doc: &Document<'a>, pixels: &mut [u8], w: i32, h: i32, stride: i32, format: c_int, matrix: &FS_MATRIX) -> Option<FPDF_PAGEOBJECT> {
        let lib = self.lib;
        if w < 1 || h < 1 || pixels.len() < stride as usize * h as usize {
            return None;
        }
        // SAFETY: the bitmap borrows `pixels`, which outlives it; PDFium copies the
        // pixels into the document when the bitmap is set.
        let bitmap = unsafe { lib.FPDFBitmap_CreateEx(w, h, format, pixels.as_mut_ptr().cast(), stride) };
        if bitmap.is_null() {
            return None;
        }
        let made = unsafe { lib.FPDFPageObj_NewImageObj(doc.handle) };
        let good = !made.is_null() && unsafe { lib.FPDFImageObj_SetBitmap(std::ptr::null_mut(), 0, made, bitmap) } != 0 && unsafe { lib.FPDFPageObj_SetMatrix(made, matrix) } != 0;
        unsafe { lib.FPDFBitmap_Destroy(bitmap) };
        if !good && !made.is_null() {
            unsafe { lib.FPDFPageObj_Destroy(made) };
        }
        good.then_some(made)
    }

    /// Replaces a picture with a copy that is black where `rect` covers it, so what
    /// was there is gone from the file and not merely covered. The copy is a new
    /// picture of its own: the original may be shared with other places on the page
    /// or in the document, and those must not change. Returns false, with the page
    /// untouched, if the picture cannot be redone this way. A picture with
    /// see-through parts does not come out the same; the caller must check the result.
    pub fn repaint_picture(&self, doc: &Document<'a>, object: usize, rect: &UserRect) -> bool {
        let lib = self.lib;
        let old = object as FPDF_PAGEOBJECT;
        let Some(index) = self.object_index(object) else { return false };
        let mut m = FS_MATRIX { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
        if unsafe { lib.FPDFPageObj_GetMatrix(old, &mut m) } == 0 {
            return false;
        }
        let det = m.a * m.d - m.b * m.c;
        if det.abs() < 1e-9 {
            return false;
        }
        let bitmap = unsafe { lib.FPDFImageObj_GetBitmap(old) };
        if bitmap.is_null() {
            return false;
        }
        let (w, h, stride, format) = unsafe { (lib.FPDFBitmap_GetWidth(bitmap).max(0) as usize, lib.FPDFBitmap_GetHeight(bitmap).max(0) as usize, lib.FPDFBitmap_GetStride(bitmap).max(0) as usize, lib.FPDFBitmap_GetFormat(bitmap)) };
        let bytes = match format {
            FPDFBITMAP_GRAY => 1,
            FPDFBITMAP_BGR => 3,
            FPDFBITMAP_BGRX | FPDFBITMAP_BGRA => 4,
            _ => 0,
        };
        let buffer = unsafe { lib.FPDFBitmap_GetBuffer(bitmap) } as *const u8;
        let mut made = None;
        if bytes > 0 && !buffer.is_null() && w > 0 && h > 0 && stride >= w * bytes {
            // SAFETY: PDFium owns `stride * h` bytes at `buffer` until the bitmap is destroyed below.
            let mut pixels = unsafe { std::slice::from_raw_parts(buffer, stride * h) }.to_vec();
            // The picture fills a unit square that its matrix lays on the page. Each
            // corner of the part goes back through the matrix to find its pixels; for a
            // picture set at an angle the box round them is taken, which only errs wide.
            let unit = |x: f32, y: f32| ((m.d * (x - m.e) - m.c * (y - m.f)) / det, (-m.b * (x - m.e) + m.a * (y - m.f)) / det);
            let corners = [unit(rect.left, rect.bottom), unit(rect.left, rect.top), unit(rect.right, rect.bottom), unit(rect.right, rect.top)];
            let (u0, u1) = corners.iter().fold((f32::MAX, f32::MIN), |(lo, hi), c| (lo.min(c.0), hi.max(c.0)));
            let (v0, v1) = corners.iter().fold((f32::MAX, f32::MIN), |(lo, hi), c| (lo.min(c.1), hi.max(c.1)));
            // One pixel wider all round, so nothing shows at the edges.
            let x0 = ((u0 * w as f32).floor() - 1.0).clamp(0.0, w as f32) as usize;
            let x1 = ((u1 * w as f32).ceil() + 1.0).clamp(0.0, w as f32) as usize;
            let y0 = (((1.0 - v1) * h as f32).floor() - 1.0).clamp(0.0, h as f32) as usize;
            let y1 = (((1.0 - v0) * h as f32).ceil() + 1.0).clamp(0.0, h as f32) as usize;
            for row in y0..y1 {
                for px in pixels[row * stride + x0 * bytes..row * stride + x1 * bytes].chunks_mut(bytes) {
                    px.fill(0);
                    if format == FPDFBITMAP_BGRA {
                        px[3] = 255;
                    }
                }
            }
            made = self.new_picture(doc, &mut pixels, w as i32, h as i32, stride as i32, format, &m);
        }
        unsafe { lib.FPDFBitmap_Destroy(bitmap) };
        let Some(made) = made else { return false };
        unsafe {
            lib.FPDFPage_InsertObjectAtIndex(self.handle, made, index);
        }
        self.remove_objects(&[object]);
        true
    }

    /// Takes everything off the page and puts one picture in its place, covering
    /// `rect`. The pixels are four bytes each: red, green, blue and one unused.
    pub fn replace_with_picture(&self, doc: &Document<'a>, mut pixels: Vec<u8>, w: i32, h: i32, rect: &UserRect) -> bool {
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let matrix = FS_MATRIX { a: rect.right - rect.left, b: 0.0, c: 0.0, d: rect.top - rect.bottom, e: rect.left, f: rect.bottom };
        let Some(made) = self.new_picture(doc, &mut pixels, w, h, w * 4, FPDFBITMAP_BGRX, &matrix) else { return false };
        let all: Vec<usize> = self.object_kinds().into_iter().map(|(object, _)| object).collect();
        self.remove_objects(&all);
        unsafe { self.lib.FPDFPage_InsertObject(self.handle, made) };
        true
    }

    /// Draws a solid black box on top of everything on the page.
    pub fn add_black_box(&self, rect: &UserRect) -> bool {
        const FILL_WINDING: c_int = 2;
        let lib = self.lib;
        let made = unsafe { lib.FPDFPageObj_CreateNewRect(rect.left, rect.bottom, rect.right - rect.left, rect.top - rect.bottom) };
        if made.is_null() {
            return false;
        }
        unsafe {
            lib.FPDFPageObj_SetFillColor(made, 0, 0, 0, 255);
            lib.FPDFPath_SetDrawMode(made, FILL_WINDING, 0);
            lib.FPDFPage_InsertObject(self.handle, made);
        }
        true
    }

    /// The annotations that touch a box, newest first: each one's place in the
    /// page's list, and whether it is a form control.
    fn annotations_touching(&self, rect: &UserRect) -> Vec<(c_int, bool)> {
        let lib = self.lib;
        let count = unsafe { lib.FPDFPage_GetAnnotCount(self.handle) }.max(0);
        (0..count)
            .rev()
            .filter_map(|index| {
                let annot = unsafe { lib.FPDFPage_GetAnnot(self.handle, index) };
                if annot.is_null() {
                    return None;
                }
                let mut raw = zero_rect();
                let known = unsafe { lib.FPDFAnnot_GetRect(annot, &mut raw) } != 0;
                let widget = unsafe { lib.FPDFAnnot_GetSubtype(annot) } as c_int == SUBTYPE_WIDGET;
                unsafe { lib.FPDFPage_CloseAnnot(annot) };
                let r = UserRect::from_raw(&raw);
                let (left, right, bottom, top) = (r.left.min(r.right), r.left.max(r.right), r.bottom.min(r.top), r.bottom.max(r.top));
                let touches = known && left < rect.right && right > rect.left && bottom < rect.top && top > rect.bottom;
                touches.then_some((index, widget))
            })
            .collect()
    }

    /// Whether a form control (a box to type in, a tick box) touches a box.
    pub fn has_form_control_touching(&self, rect: &UserRect) -> bool {
        self.annotations_touching(rect).iter().any(|(_, widget)| *widget)
    }

    /// Removes the notes, highlights, links and other annotations that touch a box:
    /// any of them may carry the words it sits on. Form controls are left alone.
    /// Returns how many went.
    pub fn remove_annotations_touching(&self, rect: &UserRect) -> u32 {
        let mut removed = 0;
        for (index, widget) in self.annotations_touching(rect) {
            if !widget && unsafe { self.lib.FPDFPage_RemoveAnnot(self.handle, index) } != 0 {
                removed += 1;
            }
        }
        removed
    }

    /// The straight lines ruled on the page, each as the thin box it covers: the
    /// borders of tables, mostly. An outlined box counts as its four sides.
    pub fn rules(&self) -> Vec<UserRect> {
        const THIN: f32 = 3.0;
        const LONG: f32 = 6.0;
        let lib = self.lib;
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        let mut out = Vec::new();
        for i in 0..count {
            let object = unsafe { lib.FPDFPage_GetObject(self.handle, i) };
            if object.is_null() || unsafe { lib.FPDFPageObj_GetType(object) } != PAGEOBJ_PATH {
                continue;
            }
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if unsafe { lib.FPDFPageObj_GetBounds(object, &mut l, &mut b, &mut r, &mut t) } == 0 {
                continue;
            }
            let (w, h) = (r - l, t - b);
            if (w <= THIN && h >= LONG) || (h <= THIN && w >= LONG) {
                out.push(UserRect { left: l, bottom: b, right: r, top: t });
            } else if w >= LONG && h >= LONG {
                // A box drawn in outline and nothing else: four straight sides.
                let (mut fill, mut stroke): (c_int, FPDF_BOOL) = (0, 0);
                let drawn = unsafe { lib.FPDFPath_GetDrawMode(object, &mut fill, &mut stroke) } != 0;
                let segments = unsafe { lib.FPDFPath_CountSegments(object) };
                if drawn && stroke != 0 && fill == 0 && (4..=6).contains(&segments) {
                    out.push(UserRect { left: l, bottom: b, right: r, top: b });
                    out.push(UserRect { left: l, bottom: t, right: r, top: t });
                    out.push(UserRect { left: l, bottom: b, right: l, top: t });
                    out.push(UserRect { left: r, bottom: b, right: r, top: t });
                }
            }
            if out.len() > 4000 {
                break;
            }
        }
        out
    }

    /// How much of the page its largest picture covers, from 0 to 1. A scanned page is
    /// one picture from edge to edge.
    pub fn largest_picture_share(&self, page_width: f32, page_height: f32) -> f32 {
        let lib = self.lib;
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        let mut largest = 0.0f32;
        for i in 0..count {
            let object = unsafe { lib.FPDFPage_GetObject(self.handle, i) };
            if object.is_null() || unsafe { lib.FPDFPageObj_GetType(object) } != PAGEOBJ_IMAGE {
                continue;
            }
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if unsafe { lib.FPDFPageObj_GetBounds(object, &mut l, &mut b, &mut r, &mut t) } != 0 {
                largest = largest.max((r - l).abs() * (t - b).abs());
            }
        }
        if page_width > 0.0 && page_height > 0.0 { (largest / (page_width * page_height)).min(1.0) } else { 0.0 }
    }

    /// Sets a word on the page with no ink: it can be found, selected and copied, but
    /// the picture of the page is what is seen. `font` None means the standard Helvetica.
    /// `place` is given the left and right edges of the word as it would be drawn at the
    /// origin, and answers with the matrix that puts it where it belongs.
    /// With `space_after`, a space follows the word in the text (taking no room in the
    /// measurement), so that words read back apart however close the picture has them.
    pub fn add_hidden_text(&self, doc: &Document<'a>, font: Option<usize>, size: f32, text: &str, space_after: bool, place: impl FnOnce(f32, f32) -> [f32; 6]) -> bool {
        const RENDER_INVISIBLE: i32 = 3;
        let lib = self.lib;
        let made = match font {
            Some(font) => unsafe { lib.FPDFPageObj_CreateTextObj(doc.handle, font as FPDF_FONT, size) },
            None => unsafe { lib.FPDFPageObj_NewTextObj(doc.handle, "Helvetica", size) },
        };
        if made.is_null() {
            return false;
        }
        let wide_text = wide(text);
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let ok = unsafe {
            lib.FPDFText_SetText(made, wide_text.as_ptr()) != 0
                && lib.FPDFPageObj_GetBounds(made, &mut l, &mut b, &mut r, &mut t) != 0
                && r > l
                && lib.FPDFTextObj_SetTextRenderMode(made, RENDER_INVISIBLE as _) != 0
                && (!space_after || lib.FPDFText_SetText(made, wide(&format!("{text} ")).as_ptr()) != 0)
        };
        if !ok {
            unsafe { lib.FPDFPageObj_Destroy(made) };
            return false;
        }
        let m = place(l, r);
        let m = FS_MATRIX { a: m[0], b: m[1], c: m[2], d: m[3], e: m[4], f: m[5] };
        unsafe {
            lib.FPDFPageObj_SetMatrix(made, &m);
            lib.FPDFPage_InsertObject(self.handle, made);
        }
        true
    }

    /// Slides objects across the page.
    pub fn shift_objects(&self, objects: &[usize], dx: f32, dy: f32) {
        for object in objects {
            unsafe { self.lib.FPDFPageObj_Transform(*object as FPDF_PAGEOBJECT, 1.0, 0.0, 0.0, 1.0, f64::from(dx), f64::from(dy)) };
        }
    }

    /// Writes the page's objects back into the page, so a save carries the changes.
    pub fn generate_content(&self) -> bool {
        unsafe { self.lib.FPDFPage_GenerateContent(self.handle) != 0 }
    }

    /// The pictures placed on the page: where each sits (user space) and its pixels as
    /// RGBA, drawn the way the page shows it (masks and colour corrections applied).
    pub fn images(
        &self,
        doc: &Document<'a>,
        max_pixels: usize,
    ) -> Vec<(UserRect, u32, u32, Vec<u8>)> {
        let lib = self.lib;
        let mut out = Vec::new();
        let count = unsafe { lib.FPDFPage_CountObjects(self.handle) }.max(0);
        for i in 0..count {
            let object = unsafe { lib.FPDFPage_GetObject(self.handle, i) };
            if object.is_null() || unsafe { lib.FPDFPageObj_GetType(object) } != PAGEOBJ_IMAGE {
                continue;
            }
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if unsafe { lib.FPDFPageObj_GetBounds(object, &mut l, &mut b, &mut r, &mut t) } == 0 {
                continue;
            }
            let bitmap =
                unsafe { lib.FPDFImageObj_GetRenderedBitmap(doc.handle, self.handle, object) };
            if bitmap.is_null() {
                continue;
            }
            let (w, h, stride, format) = unsafe {
                (
                    lib.FPDFBitmap_GetWidth(bitmap).max(0) as usize,
                    lib.FPDFBitmap_GetHeight(bitmap).max(0) as usize,
                    lib.FPDFBitmap_GetStride(bitmap).max(0) as usize,
                    lib.FPDFBitmap_GetFormat(bitmap),
                )
            };
            let buffer = unsafe { lib.FPDFBitmap_GetBuffer(bitmap) } as *const u8;
            let bytes_per_pixel = match format {
                FPDFBITMAP_GRAY => 1,
                FPDFBITMAP_BGR => 3,
                FPDFBITMAP_BGRX | FPDFBITMAP_BGRA => 4,
                _ => 0,
            };
            if !buffer.is_null()
                && bytes_per_pixel > 0
                && w > 0
                && h > 0
                && w * h <= max_pixels
                && stride >= w * bytes_per_pixel
            {
                // SAFETY: PDFium owns `stride * h` bytes at `buffer` until the bitmap is destroyed below.
                let data = unsafe { std::slice::from_raw_parts(buffer, stride * h) };
                let mut rgba = Vec::with_capacity(w * h * 4);
                for row in data.chunks(stride).take(h) {
                    for px in row[..w * bytes_per_pixel].chunks(bytes_per_pixel) {
                        match format {
                            FPDFBITMAP_GRAY => rgba.extend_from_slice(&[px[0], px[0], px[0], 255]),
                            FPDFBITMAP_BGRA => {
                                rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]])
                            }
                            _ => rgba.extend_from_slice(&[px[2], px[1], px[0], 255]),
                        }
                    }
                }
                out.push((
                    UserRect {
                        left: l,
                        bottom: b,
                        right: r,
                        top: t,
                    },
                    w as u32,
                    h as u32,
                    rgba,
                ));
            }
            unsafe { lib.FPDFBitmap_Destroy(bitmap) };
        }
        out
    }

    pub fn links(&self, doc: &Document<'a>) -> Vec<(UserRect, Target)> {
        let mut out = Vec::new();
        let mut pos: c_int = 0;
        let mut link: FPDF_LINK = std::ptr::null_mut();
        while unsafe {
            self.lib
                .FPDFLink_Enumerate(self.handle, &mut pos, &mut link)
        } != 0
        {
            let mut rect = zero_rect();
            if unsafe { self.lib.FPDFLink_GetAnnotRect(link, &mut rect) } == 0 {
                continue;
            }
            let dest = unsafe { self.lib.FPDFLink_GetDest(doc.handle, link) };
            let action = unsafe { self.lib.FPDFLink_GetAction(link) };
            out.push((UserRect::from_raw(&rect), doc.resolve(dest, action)));
        }
        out
    }

    // ---- annotations ----------------------------------------------------------------

    /// The form control held by annotation `index`, if that annotation is one.
    pub fn widget(&self, index: u32) -> Option<Widget> {
        if self.form.is_null() {
            return None;
        }
        let annot = self.annotation(index)?;
        if annot.subtype() != SUBTYPE_WIDGET {
            return None;
        }
        let (lib, form, a) = (self.lib, self.form, annot.handle);
        let kind = unsafe { lib.FPDFAnnot_GetFormFieldType(form, a) };
        if kind < 0 {
            return None;
        }
        let options = (0..unsafe { lib.FPDFAnnot_GetOptionCount(form, a) }.max(0))
            .map(|i| {
                let label = utf16_out(|buf, len| unsafe {
                    lib.FPDFAnnot_GetOptionLabel(form, a, i, buf.cast(), len)
                });
                (
                    label,
                    unsafe { lib.FPDFAnnot_IsOptionSelected(form, a, i) } != 0,
                )
            })
            .collect();
        Some(Widget {
            kind,
            flags: unsafe { lib.FPDFAnnot_GetFormFieldFlags(form, a) },
            name: utf16_out(|buf, len| unsafe {
                lib.FPDFAnnot_GetFormFieldName(form, a, buf.cast(), len)
            }),
            label: utf16_out(|buf, len| unsafe {
                lib.FPDFAnnot_GetFormFieldAlternateName(form, a, buf.cast(), len)
            }),
            value: utf16_out(|buf, len| unsafe {
                lib.FPDFAnnot_GetFormFieldValue(form, a, buf.cast(), len)
            }),
            checked: unsafe { lib.FPDFAnnot_IsChecked(form, a) } != 0,
            options,
            rect: annot.rect(),
        })
    }

    /// Replaces what is typed in a text box or an editable drop-down.
    pub fn set_widget_text(&self, index: u32, text: &str) -> bool {
        let Some(annot) = self.annotation(index) else {
            return false;
        };
        let text = wide(text);
        unsafe {
            if self.form.is_null() || self.lib.FORM_SetFocusedAnnot(self.form, annot.handle) == 0 {
                return false;
            }
            self.lib.FORM_SelectAllText(self.form, self.handle);
            self.lib
                .FORM_ReplaceSelection(self.form, self.handle, text.as_ptr());
            // Leaving the box is what makes PDFium keep the new words and redraw the box.
            self.lib.FORM_ForceToKillFocus(self.form);
        }
        true
    }

    /// Clicks a tick box or option button, as a mouse would.
    pub fn click_widget(&self, index: u32) -> bool {
        let Some(annot) = self.annotation(index) else {
            return false;
        };
        if self.form.is_null() {
            return false;
        }
        let r = annot.rect();
        let (x, y) = (
            f64::from(r.left + r.right) / 2.0,
            f64::from(r.bottom + r.top) / 2.0,
        );
        unsafe {
            self.lib.FORM_OnMouseMove(self.form, self.handle, 0, x, y);
            self.lib.FORM_OnLButtonDown(self.form, self.handle, 0, x, y);
            self.lib.FORM_OnLButtonUp(self.form, self.handle, 0, x, y);
            self.lib.FORM_ForceToKillFocus(self.form);
        }
        true
    }

    /// Picks (or unpicks) one choice of a drop-down or list.
    pub fn select_widget_option(&self, index: u32, option: u32, selected: bool) -> bool {
        let Some(annot) = self.annotation(index) else {
            return false;
        };
        unsafe {
            if self.form.is_null() || self.lib.FORM_SetFocusedAnnot(self.form, annot.handle) == 0 {
                return false;
            }
            let ok = self.lib.FORM_SetIndexSelected(
                self.form,
                self.handle,
                option as c_int,
                FPDF_BOOL::from(selected),
            ) != 0;
            self.lib.FORM_ForceToKillFocus(self.form);
            ok
        }
    }

    pub fn annotation_count(&self) -> u32 {
        unsafe { self.lib.FPDFPage_GetAnnotCount(self.handle) }.max(0) as u32
    }

    pub fn annotation(&self, index: u32) -> Option<Annot<'a>> {
        let handle = unsafe { self.lib.FPDFPage_GetAnnot(self.handle, index as c_int) };
        (!handle.is_null()).then_some(Annot {
            lib: self.lib,
            handle,
        })
    }

    pub fn create_annotation(&self, subtype: c_int) -> Option<Annot<'a>> {
        let handle = unsafe {
            self.lib
                .FPDFPage_CreateAnnot(self.handle, subtype as FPDF_ANNOTATION_SUBTYPE)
        };
        (!handle.is_null()).then_some(Annot {
            lib: self.lib,
            handle,
        })
    }

    pub fn remove_annotation(&self, index: u32) -> bool {
        unsafe { self.lib.FPDFPage_RemoveAnnot(self.handle, index as c_int) != 0 }
    }
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        if !self.form.is_null() {
            unsafe { self.lib.FORM_OnBeforeClosePage(self.handle, self.form) };
        }
        unsafe { self.lib.FPDF_ClosePage(self.handle) };
    }
}

/// One annotation on a page. Dropping it only releases the handle.
pub struct Annot<'a> {
    lib: Lib<'a>,
    handle: FPDF_ANNOTATION,
}

impl Annot<'_> {
    pub fn subtype(&self) -> c_int {
        unsafe { self.lib.FPDFAnnot_GetSubtype(self.handle) as c_int }
    }

    pub fn rect(&self) -> UserRect {
        let mut rect = zero_rect();
        unsafe { self.lib.FPDFAnnot_GetRect(self.handle, &mut rect) };
        UserRect::from_raw(&rect)
    }

    pub fn set_rect(&self, rect: UserRect) -> bool {
        unsafe { self.lib.FPDFAnnot_SetRect(self.handle, &rect.to_raw()) != 0 }
    }

    pub fn string(&self, key: &str) -> String {
        utf16_out(|buf, len| unsafe {
            self.lib
                .FPDFAnnot_GetStringValue(self.handle, key, buf.cast(), len)
        })
    }

    /// Sets the drawing instructions the annotation is shown with, in page coordinates.
    pub fn set_appearance(&self, content: &str) -> bool {
        let value = wide(content);
        unsafe { self.lib.FPDFAnnot_SetAP(self.handle, 0, value.as_ptr()) != 0 }
    }

    pub fn set_string(&self, key: &str, value: &str) -> bool {
        let value = wide(value);
        unsafe {
            self.lib
                .FPDFAnnot_SetStringValue(self.handle, key, value.as_ptr())
                != 0
        }
    }

    pub fn number(&self, key: &str) -> Option<f32> {
        let mut value = 0f32;
        (unsafe {
            self.lib
                .FPDFAnnot_GetNumberValue(self.handle, key, &mut value)
        } != 0)
            .then_some(value)
    }

    /// The annotation's colour as (r, g, b, a). PDFium only reports it while the
    /// annotation has no appearance stream yet.
    pub fn color(&self, interior: bool) -> Option<[u8; 4]> {
        let (mut r, mut g, mut b, mut a): (c_uint, c_uint, c_uint, c_uint) = (0, 0, 0, 0);
        let kind = if interior {
            ANNOT_INTERIOR_COLOR
        } else {
            ANNOT_COLOR
        };
        let ok = unsafe {
            self.lib
                .FPDFAnnot_GetColor(self.handle, kind, &mut r, &mut g, &mut b, &mut a)
        };
        (ok != 0).then_some([r as u8, g as u8, b as u8, a as u8])
    }

    /// Only works before the annotation has an appearance stream.
    pub fn set_color(&self, interior: bool, rgba: [u8; 4]) -> bool {
        let kind = if interior {
            ANNOT_INTERIOR_COLOR
        } else {
            ANNOT_COLOR
        };
        unsafe {
            self.lib.FPDFAnnot_SetColor(
                self.handle,
                kind,
                rgba[0] as c_uint,
                rgba[1] as c_uint,
                rgba[2] as c_uint,
                rgba[3] as c_uint,
            ) != 0
        }
    }

    pub fn border_width(&self) -> Option<f32> {
        let (mut h, mut v, mut w) = (0f32, 0f32, 0f32);
        (unsafe {
            self.lib
                .FPDFAnnot_GetBorder(self.handle, &mut h, &mut v, &mut w)
        } != 0)
            .then_some(w)
    }

    pub fn set_border_width(&self, width: f32) -> bool {
        unsafe { self.lib.FPDFAnnot_SetBorder(self.handle, 0.0, 0.0, width) != 0 }
    }

    /// The quadrilaterals a text markup covers, each as its bounding rectangle.
    pub fn quads(&self) -> Vec<UserRect> {
        let count = unsafe { self.lib.FPDFAnnot_CountAttachmentPoints(self.handle) };
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let mut q = FS_QUADPOINTSF {
                x1: 0.0,
                y1: 0.0,
                x2: 0.0,
                y2: 0.0,
                x3: 0.0,
                y3: 0.0,
                x4: 0.0,
                y4: 0.0,
            };
            if unsafe {
                self.lib
                    .FPDFAnnot_GetAttachmentPoints(self.handle, i, &mut q)
            } == 0
            {
                continue;
            }
            let xs = [q.x1, q.x2, q.x3, q.x4];
            let ys = [q.y1, q.y2, q.y3, q.y4];
            out.push(UserRect {
                left: xs.iter().copied().fold(f32::INFINITY, f32::min),
                right: xs.iter().copied().fold(f32::NEG_INFINITY, f32::max),
                bottom: ys.iter().copied().fold(f32::INFINITY, f32::min),
                top: ys.iter().copied().fold(f32::NEG_INFINITY, f32::max),
            });
        }
        out
    }

    /// Adds one quadrilateral given by its corners in the order the PDF format wants:
    /// top-left, top-right, bottom-left, bottom-right, as the text reads.
    pub fn add_quad(&self, corners: [(f32, f32); 4]) -> bool {
        let q = FS_QUADPOINTSF {
            x1: corners[0].0,
            y1: corners[0].1,
            x2: corners[1].0,
            y2: corners[1].1,
            x3: corners[2].0,
            y3: corners[2].1,
            x4: corners[3].0,
            y4: corners[3].1,
        };
        unsafe { self.lib.FPDFAnnot_AppendAttachmentPoints(self.handle, &q) != 0 }
    }

    pub fn ink_strokes(&self) -> Vec<Vec<(f32, f32)>> {
        let count = unsafe { self.lib.FPDFAnnot_GetInkListCount(self.handle) };
        let mut out = Vec::new();
        for i in 0..count {
            let n = unsafe {
                self.lib
                    .FPDFAnnot_GetInkListPath(self.handle, i, std::ptr::null_mut(), 0)
            };
            let mut points = vec![FS_POINTF { x: 0.0, y: 0.0 }; n as usize];
            if n > 0 {
                unsafe {
                    self.lib
                        .FPDFAnnot_GetInkListPath(self.handle, i, points.as_mut_ptr(), n)
                };
            }
            out.push(points.iter().map(|p| (p.x, p.y)).collect());
        }
        out
    }

    pub fn add_ink_stroke(&self, points: &[(f32, f32)]) -> bool {
        let raw: Vec<FS_POINTF> = points.iter().map(|&(x, y)| FS_POINTF { x, y }).collect();
        unsafe {
            self.lib
                .FPDFAnnot_AddInkStroke(self.handle, raw.as_ptr(), raw.len())
                >= 0
        }
    }

    /// The drawing instructions of the normal appearance, if the annotation has one.
    pub fn appearance(&self) -> String {
        utf16_out(|buf, len| unsafe { self.lib.FPDFAnnot_GetAP(self.handle, 0, buf.cast(), len) })
    }

    /// Adds text to a stamp annotation, which then owns it.
    pub fn append(&self, object: TextObject) -> bool {
        let ok = unsafe { self.lib.FPDFAnnot_AppendObject(self.handle, object.handle) != 0 };
        if ok {
            std::mem::forget(object);
        }
        ok
    }

    pub fn set_printable(&self) -> bool {
        let flags = unsafe { self.lib.FPDFAnnot_GetFlags(self.handle) };
        unsafe {
            self.lib
                .FPDFAnnot_SetFlags(self.handle, flags | ANNOT_FLAG_PRINT)
                != 0
        }
    }
}

impl Drop for Annot<'_> {
    fn drop(&mut self) {
        unsafe { self.lib.FPDFPage_CloseAnnot(self.handle) };
    }
}
