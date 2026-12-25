//! Toolbox page "Xem log": a read-only viewer for local log files of any size.
//!
//! A worker thread indexes the byte offset of every line start (4 MiB chunks, UTF-8 or UTF-16)
//! and keeps polling the file, so growth is picked up (tail -f) and truncation or rotation (the
//! first bytes changed) restarts the index. The view reads only the lines on screen with
//! seek + read and draws them itself (virtual rows, so millions of lines never become millions of
//! pixels). A second worker runs the filter (text or regex, level toggles) over the whole file
//! and keeps the list of matching lines; the view shows only those or highlights them.
//! Several files can be open at once, as tabs. Lines can be bookmarked (kept per file), and
//! highlight rules colour every match of a regex in a chosen colour (kept in the settings).
//! The log itself is never opened for writing; "Xuất" writes the shown lines to a new file the
//! user picks (never the log itself).
//! Lines with a timestamp (ISO 8601, Apache, syslog, time of day) can be filtered to a time range,
//! and a third worker draws a histogram of the lines by level over time.
//! The workers poll a file only while the page shows it (or follows the current file); hidden,
//! they park and are woken when the page is drawn again.
//! A gzip file (a rotated log) is unpacked to a temporary file first, deleted with its tab.

use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, FontId, Key, RichText, Sense, Stroke, Vec2};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::i18n::{t, tf};

/// Bytes read per step while indexing.
const CHUNK: usize = 4 << 20;
/// At most this much of one line is read (a minified 1 GB line stays cheap).
const MAX_LINE_READ: u64 = 256 * 1024;
/// At most this many chars of a line are drawn.
const MAX_SHOW_CHARS: usize = 8_000;
/// How often the workers look at the file again once they caught up.
const POLL: Duration = Duration::from_millis(400);
/// The filter reads the file in spans of at most this many bytes.
const FILTER_SPAN: u64 = 16 << 20;
const MAX_COPY_LINES: usize = 200_000;
/// Copying stops after this much text (200 000 long lines would not fit in memory).
const MAX_COPY_BYTES: usize = 32 << 20;
const MAX_RECENT: usize = 12;
/// Open tabs at most; opening one more closes the oldest one in the background.
const MAX_TABS: usize = 12;
/// Files whose bookmarks are kept, and bookmarks per file.
const MAX_MARK_FILES: usize = 40;
const MAX_MARKS: usize = 1000;
const MAX_RULES: usize = 40;
/// A gzip log unpacks to at most this much: it goes through memory.
const MAX_GZ: u64 = 256 << 20;
const AMBER: Color32 = Color32::from_rgb(0xd9, 0x8e, 0x1c);
const BLUE: Color32 = Color32::from_rgb(0x3b, 0x8e, 0xd8);

// ---------------------------------------------------------------------------------------------
// Encoding

/// The text encoding of a file: from its BOM, or guessed from where the zero bytes are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Enc {
    Utf8,
    Utf16Le,
    Utf16Be,
}

impl Enc {
    fn label(self) -> &'static str {
        match self {
            Enc::Utf8 => "UTF-8",
            Enc::Utf16Le => "UTF-16 LE",
            Enc::Utf16Be => "UTF-16 BE",
        }
    }
}

/// The encoding and the BOM length from the first bytes of a file.
pub fn detect_encoding(head: &[u8]) -> (Enc, u64) {
    if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return (Enc::Utf8, 3);
    }
    if head.starts_with(&[0xFF, 0xFE]) {
        return (Enc::Utf16Le, 2);
    }
    if head.starts_with(&[0xFE, 0xFF]) {
        return (Enc::Utf16Be, 2);
    }
    // No BOM: UTF-16 text of mostly ASCII has a zero in every other byte.
    let pairs = head.len().min(4096) / 2;
    if pairs >= 8 {
        let (mut even0, mut odd0) = (0usize, 0usize);
        for k in 0..pairs {
            even0 += (head[2 * k] == 0) as usize;
            odd0 += (head[2 * k + 1] == 0) as usize;
        }
        if odd0 * 10 >= pairs * 4 && even0 * 10 <= pairs {
            return (Enc::Utf16Le, 0);
        }
        if even0 * 10 >= pairs * 4 && odd0 * 10 <= pairs {
            return (Enc::Utf16Be, 0);
        }
    }
    (Enc::Utf8, 0)
}

/// Bytes to text (invalid sequences become U+FFFD), without the line break at the end.
pub fn decode(bytes: &[u8], enc: Enc) -> String {
    let mut s = match enc {
        Enc::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Enc::Utf16Le | Enc::Utf16Be => {
            let units: Vec<u16> = bytes.chunks_exact(2).map(|c| if enc == Enc::Utf16Le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
            let mut s = String::from_utf16_lossy(&units);
            if bytes.len() % 2 == 1 {
                s.push('\u{FFFD}');
            }
            s
        }
    };
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
    if s.contains('\x1b') { strip_ansi(&s) } else { s }
}

/// Text without its terminal escape sequences (colours, cursor moves, titles, links): a log
/// captured from a console showed them as "[32m" around the words, and hid its levels.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.peek().copied() {
            // CSI: parameters, then one final character.
            Some('[') => {
                it.next();
                while it.next_if(|c| matches!(c, ' '..='?')).is_some() {}
                it.next_if(|c| matches!(c, '@'..='~'));
            }
            // OSC: up to BEL, or to the next escape (ESC \ ends it, and is dropped below).
            Some(']') => {
                while it.next_if(|c| *c != '\x07' && *c != '\x1b').is_some() {}
                it.next_if_eq(&'\x07');
            }
            // Two-character sequences, with an optional intermediate (ESC ( B).
            Some(' '..='/') => {
                it.next();
                it.next_if(|c| matches!(c, '0'..='~'));
            }
            Some('0'..='~') => {
                it.next();
            }
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Line index

/// Finds line starts in a stream fed in chunks of any size: a UTF-16 newline split across two
/// chunks is still found, and only at a unit boundary.
pub struct LineIndexer {
    enc: Enc,
    /// Absolute offset of the next byte to be fed.
    pos: u64,
    /// The first byte of a UTF-16 unit whose second byte is in the next chunk.
    carry: Option<u8>,
}

impl LineIndexer {
    pub fn new(enc: Enc, start: u64) -> Self {
        LineIndexer { enc, pos: start, carry: None }
    }

    /// Feeds the next bytes and pushes the offset of every line start that follows a newline.
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<u64>) {
        match self.enc {
            Enc::Utf8 => {
                for (i, _) in chunk.iter().enumerate().filter(|(_, b)| **b == b'\n') {
                    out.push(self.pos + i as u64 + 1);
                }
            }
            Enc::Utf16Le | Enc::Utf16Be => {
                let le = self.enc == Enc::Utf16Le;
                let nl = |a: u8, b: u8| if le { a == b'\n' && b == 0 } else { a == 0 && b == b'\n' };
                let mut i = 0;
                if let Some(c) = self.carry.take() {
                    if chunk.is_empty() {
                        self.carry = Some(c);
                        return;
                    }
                    if nl(c, chunk[0]) {
                        out.push(self.pos + 1);
                    }
                    i = 1;
                }
                while i + 1 < chunk.len() {
                    if nl(chunk[i], chunk[i + 1]) {
                        out.push(self.pos + i as u64 + 2);
                    }
                    i += 2;
                }
                if i < chunk.len() {
                    self.carry = Some(chunk[i]);
                }
            }
        }
        self.pos += chunk.len() as u64;
    }
}

/// Bytes that tell a log that grew from another file under the same name: its first ones, and the
/// last ones indexed (many logs open with the same banner). NUL padding at the end of either is left
/// out: a file allocated ahead of its text gets the text there later, and is still the same log.
#[derive(Clone, Default)]
struct FileSig {
    head: Vec<u8>,
    /// Where `tail` ends in the file.
    end: u64,
    tail: Vec<u8>,
}

fn trim_nul(b: &[u8]) -> &[u8] {
    &b[..b.iter().rposition(|c| *c != 0).map_or(0, |i| i + 1)]
}

impl FileSig {
    /// Notes the bytes just indexed, `chunk` at offset `at`.
    fn feed(&mut self, at: u64, chunk: &[u8]) {
        let b = trim_nul(chunk);
        if b.is_empty() {
            return;
        }
        if self.end != at {
            self.tail.clear();
        }
        self.tail.extend_from_slice(&b[b.len().saturating_sub(256)..]);
        let over = self.tail.len().saturating_sub(256);
        self.tail.drain(..over);
        self.end = at + b.len() as u64;
    }

    /// `f` still has the bytes indexed last.
    fn tail_in(&self, f: &mut File) -> std::io::Result<bool> {
        Ok(self.tail.is_empty() || read_at(f, self.end - self.tail.len() as u64, self.tail.len() as u64)? == self.tail)
    }

    /// `f` is the file that was indexed (it may have grown).
    fn holds(&self, f: &mut File) -> std::io::Result<bool> {
        Ok(read_at(f, 0, self.head.len() as u64)? == self.head && self.tail_in(f)?)
    }

    /// An error unless `f` is the file that was indexed.
    fn check(&self, f: &mut File) -> std::io::Result<()> {
        if self.holds(f)? { Ok(()) } else { Err(std::io::Error::other(t("File đã bị thay thế trong lúc đang đọc: hãy thử lại"))) }
    }
}

/// What the index worker knows about the file.
pub struct Index {
    pub enc: Enc,
    /// Start offset of every line; the first is the end of the BOM.
    pub starts: Vec<u64>,
    /// Bytes indexed so far.
    pub scanned: u64,
    /// File size at the last look.
    pub len: u64,
    /// Bumped when the index restarts (file truncated, rotated or replaced).
    pub generation: u64,
    pub indexing: bool,
    pub error: Option<String>,
    /// Belongs to the bytes up to `scanned`.
    sig: FileSig,
}

impl Default for Index {
    fn default() -> Self {
        Index { enc: Enc::Utf8, starts: Vec::new(), scanned: 0, len: 0, generation: 0, indexing: true, error: None, sig: FileSig::default() }
    }
}

impl Index {
    /// Lines in the file: a last line without a line break counts, the empty "line" after a
    /// final break does not.
    pub fn lines(&self) -> u64 {
        match self.starts.last() {
            None => 0,
            Some(&last) if last < self.scanned => self.starts.len() as u64,
            Some(_) => self.starts.len() as u64 - 1,
        }
    }

    /// Lines whose line break has been seen (they will not change any more).
    pub fn complete(&self) -> u64 {
        self.starts.len().saturating_sub(1) as u64
    }

    /// Byte range of line `i`, line break included.
    pub fn range(&self, i: u64) -> Option<(u64, u64)> {
        let i = i as usize;
        let s = *self.starts.get(i)?;
        let e = self.starts.get(i + 1).copied().unwrap_or(self.scanned);
        (e > s || i + 1 < self.starts.len() || s < self.scanned).then_some((s, e))
    }
}

struct Shared {
    index: RwLock<Index>,
    stop: AtomicBool,
    /// When the page last drew this file (None: always counts as shown, for the tests).
    seen: Mutex<Option<Instant>>,
    /// The page follows this file (tail -f): it keeps polling even while hidden.
    follow: AtomicBool,
    /// A worker is parked, or about to be: the next frame wakes it.
    parked: AtomicBool,
    /// The worker threads, woken when the page shows the file again or closes it.
    threads: Mutex<Vec<std::thread::Thread>>,
}

/// The page counts as hidden when it has not drawn the file for this long.
const HIDDEN_AFTER: Duration = Duration::from_secs(2);
/// A page on screen draws itself this often even when nothing happens: a frame is the only sign that
/// it is still shown, and without one the workers would park and the log stop updating.
const SHOWN_TICK: Duration = Duration::from_secs(1);
/// Polling a file that cannot be opened.
const MISSING_POLL: Duration = Duration::from_secs(2);

impl Shared {
    fn new(track: bool) -> Shared {
        Shared { index: RwLock::new(Index::default()), stop: AtomicBool::new(false), seen: Mutex::new(track.then(Instant::now)), follow: AtomicBool::new(false), parked: AtomicBool::new(false), threads: Mutex::new(Vec::new()) }
    }

    fn hidden(&self) -> bool {
        self.seen.lock().ok().and_then(|g| *g).is_some_and(|t| t.elapsed() >= HIDDEN_AFTER)
    }

    /// The calling worker can be woken by `wake` until the returned guard drops (when it ends).
    fn register(self: &Arc<Self>) -> Registered {
        let me = std::thread::current();
        let id = me.id();
        if let Ok(mut g) = self.threads.lock() {
            g.push(me);
        }
        Registered { sh: self.clone(), id }
    }

    fn wake(&self) {
        if let Ok(g) = self.threads.lock() {
            g.iter().for_each(|t| t.unpark());
        }
    }

    /// Notes that the page drew the file now; wakes the workers that are parked.
    fn mark_seen(&self) {
        if let Ok(mut g) = self.seen.lock() {
            *g = Some(Instant::now());
        }
        if self.parked.swap(false, Ordering::SeqCst) {
            self.wake();
        }
    }

    /// Waits before the next look at the file: `base` while the page shows it (or follows it),
    /// else parks until the page shows the file again, closes it or drops the job: a hidden page
    /// costs no wake-ups at all. (A spurious wake-up only means one more look and park.)
    fn idle(&self, base: Duration) {
        if self.hidden() && !self.follow.load(Ordering::Relaxed) {
            self.parked.store(true, Ordering::SeqCst);
            // Shown since the look above? Then that frame may not have seen the flag.
            if self.hidden() {
                std::thread::park();
            }
        } else {
            std::thread::sleep(base);
        }
    }
}

/// A worker's place in `Shared::threads`; dropping it (the worker ended) takes it out.
struct Registered {
    sh: Arc<Shared>,
    id: std::thread::ThreadId,
}

impl Drop for Registered {
    fn drop(&mut self) {
        if let Ok(mut g) = self.sh.threads.lock() {
            g.retain(|t| t.id() != self.id);
        }
    }
}

/// Reads `len` bytes at `start` (fewer at the end of the file).
fn read_at(f: &mut File, start: u64, len: u64) -> std::io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity(len as usize);
    f.take(len).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Reads `len` bytes at `start`; fewer is an error (the file was cut since it was indexed).
fn read_full(f: &mut File, start: u64, len: u64) -> std::io::Result<Vec<u8>> {
    let b = read_at(f, start, len)?;
    if (b.len() as u64) < len { Err(std::io::ErrorKind::UnexpectedEof.into()) } else { Ok(b) }
}

/// Failed reads in a row after which a worker shows the error (it goes on trying).
const FAILS_SHOWN: u32 = 3;

/// The text of a batch of whole lines (`offs`: their starts, and the end of the last), at most
/// `MAX_LINE_READ` bytes of each. All of them or an error: a line that was not read must not pass for an
/// empty one.
fn read_batch(f: &mut File, enc: Enc, offs: &[u64]) -> std::io::Result<Vec<String>> {
    let (s, e) = (offs[0], offs[offs.len() - 1]);
    if e - s > FILTER_SPAN {
        // One huge line.
        return Ok(vec![decode(&read_full(f, s, (e - s).min(MAX_LINE_READ) & !1)?, enc)]);
    }
    let bytes = read_full(f, s, e - s)?;
    Ok(offs
        .windows(2)
        .map(|w| {
            let a = (w[0] - s) as usize;
            let b = ((w[1] - s) as usize).min(a + MAX_LINE_READ as usize);
            let b = if enc == Enc::Utf8 { b } else { a + ((b - a) & !1) };
            decode(&bytes[a..b], enc)
        })
        .collect())
}

/// Reads line text from a byte range, at most `MAX_LINE_READ` bytes of it. The bool says
/// whether the line was cut.
fn read_range(f: &mut File, enc: Enc, (s, e): (u64, u64)) -> std::io::Result<(String, bool)> {
    let mut n = (e - s).min(MAX_LINE_READ);
    if enc != Enc::Utf8 {
        n &= !1;
    }
    Ok((decode(&read_full(f, s, n)?, enc), e - s > n))
}

/// Whether the file is gzip, by its first bytes (the names of rotated logs vary).
fn is_gz(path: &Path) -> bool {
    let mut b = [0u8; 3];
    File::open(path).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == [0x1f, 0x8b, 8]
}

/// The temporary file a gzip log is unpacked to, deleted when dropped. It is held open so that
/// others can read it but not delete it: what `sweep_unpacked` can delete is left from a run that
/// ended without doing so.
struct Unpacked {
    path: PathBuf,
    file: Option<File>,
}

fn unpacked_dir() -> PathBuf {
    std::env::temp_dir().join("devsuite-logview")
}

/// Deletes the unpacked logs no running app uses.
fn sweep_unpacked() {
    // Elsewhere than on Windows an open file can be deleted too.
    #[cfg(windows)]
    for e in std::fs::read_dir(unpacked_dir()).into_iter().flatten().flatten() {
        let _ = std::fs::remove_file(e.path());
    }
}

impl Unpacked {
    fn new() -> std::io::Result<Unpacked> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        sweep_unpacked();
        std::fs::create_dir_all(unpacked_dir())?;
        let path = unpacked_dir().join(format!("{}-{}.log", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.share_mode(1); // FILE_SHARE_READ
        }
        let file = Some(o.open(&path)?);
        Ok(Unpacked { path, file })
    }

    /// Unpacks the gzip file `src` into it.
    fn fill(&mut self, src: &Path) -> Result<(), String> {
        let too_big = || tf(format!("File .gz giải nén ra quá {} MB: hãy tự giải nén rồi mở file đó", MAX_GZ >> 20));
        if std::fs::metadata(src).map_err(|e| e.to_string())?.len() > MAX_GZ {
            return Err(too_big());
        }
        let packed = std::fs::read(src).map_err(|e| e.to_string())?;
        // Its own message for the size names the limit of the other page; no other one has a size.
        let text = crate::tb_encode::gunzip(&packed, MAX_GZ as usize).map_err(|e| if e.contains(" MB") { too_big() } else { e })?;
        let f = self.file.as_mut().ok_or("closed")?;
        std::io::Write::write_all(f, &text).map_err(|e| e.to_string())
    }
}

impl Drop for Unpacked {
    fn drop(&mut self) {
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

fn index_worker(path: PathBuf, sh: Arc<Shared>, ctx: egui::Context) {
    // The encoding guess, and how many bytes it was made from.
    let mut guess = (Enc::Utf8, 0u64);
    let mut guess_len = 0usize;
    let mut ix: Option<LineIndexer> = None;
    let mut buf = vec![0u8; CHUNK];
    let mut last_paint = Instant::now();
    let _reg = sh.register();
    while !sh.stop.load(Ordering::Relaxed) {
        // A fresh handle on every round: a rotated log is a new file under the same name.
        // Its size comes with it: a failed size query must not pass for a file cut to nothing (that
        // drops the bookmarks).
        let (mut f, len) = match File::open(&path).and_then(|f| f.metadata().map(|m| (f, m.len()))) {
            Ok(x) => x,
            Err(e) => {
                let mut w = sh.index.write().unwrap();
                if w.error.is_none() {
                    w.error = Some(e.to_string());
                    w.indexing = false;
                    ctx.request_repaint();
                }
                drop(w);
                sh.idle(MISSING_POLL);
                continue;
            }
        };
        // A head that cannot be read (a range locked by the writer) would look like a new file
        // and restart the index with a wrong encoding guess: wait and look again instead.
        let sig = sh.index.read().unwrap().sig.clone();
        let looked = read_at(&mut f, 0, len.min(4096)).and_then(|h| Ok((sig.tail_in(&mut f)?, h)));
        let (same_tail, head) = match looked {
            Ok(x) => x,
            Err(e) => {
                // Never read yet: say why instead of "loading" for ever.
                let mut w = sh.index.write().unwrap();
                if ix.is_none() && w.error.is_none() {
                    w.error = Some(e.to_string());
                    w.indexing = false;
                    ctx.request_repaint();
                }
                drop(w);
                sh.idle(MISSING_POLL);
                continue;
            }
        };
        // The file is back (it could not be opened before): drop the error even when nothing
        // else changed, or the page would keep showing it.
        if sh.index.read().unwrap().error.is_some() {
            sh.index.write().unwrap().error = None;
            ctx.request_repaint();
        }
        let scanned = sh.index.read().unwrap().scanned;
        let now = detect_encoding(&head);
        // A log opened while empty (or with only its first bytes there) was guessed from too little:
        // start again when the full head says something else.
        let reguess = guess_len < 4096 && head.len() > guess_len && now != guess;
        let reset = ix.is_none() || len < scanned || !head.starts_with(&sig.head) || !same_tail || reguess;
        if reset {
            guess = now;
            let (enc, bom) = now;
            let bom = bom.min(len);
            let mut w = sh.index.write().unwrap();
            let generation = w.generation + 1;
            *w = Index { enc, starts: vec![bom], scanned: bom, len, generation, indexing: true, error: None, sig: FileSig::default() };
            drop(w);
            ix = Some(LineIndexer::new(enc, bom));
            ctx.request_repaint();
        }
        guess_len = head.len();
        if reset || trim_nul(&head) != sig.head {
            sh.index.write().unwrap().sig.head = trim_nul(&head).to_vec();
        }
        let indexer = ix.as_mut().unwrap();
        let mut pos = sh.index.read().unwrap().scanned;
        if len > pos && f.seek(SeekFrom::Start(pos)).is_ok() {
            {
                let mut w = sh.index.write().unwrap();
                w.indexing = true;
                w.len = len;
                w.error = None;
            }
            let mut found = Vec::new();
            let start = pos;
            loop {
                if sh.stop.load(Ordering::Relaxed) {
                    return;
                }
                let n = match f.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                found.clear();
                indexer.feed(&buf[..n], &mut found);
                let mut w = sh.index.write().unwrap();
                w.sig.feed(pos, &buf[..n]);
                pos += n as u64;
                w.starts.extend_from_slice(&found);
                w.scanned = pos;
                w.len = w.len.max(pos);
                drop(w);
                if last_paint.elapsed() > Duration::from_millis(120) {
                    last_paint = Instant::now();
                    ctx.request_repaint();
                }
            }
            ctx.request_repaint();
            // Nothing could be read past `pos` although the size says there is more (a range
            // locked by the writer, a read error, a size that runs ahead of the data): wait like
            // a caught-up file instead of trying again at once, which would spin a core.
            if pos > start {
                continue;
            }
        }
        {
            let mut w = sh.index.write().unwrap();
            if w.indexing {
                w.indexing = false;
                ctx.request_repaint();
            }
        }
        sh.idle(POLL);
    }
}

// ---------------------------------------------------------------------------------------------
// Levels

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

const LEVELS: [Level; 5] = [Level::Error, Level::Warn, Level::Info, Level::Debug, Level::Trace];

impl Level {
    fn name(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }

    fn color(self, p: &Palette) -> Color32 {
        let c = match self {
            Level::Error => kit::RED,
            Level::Warn => AMBER,
            Level::Info => BLUE,
            Level::Debug => p.fg3,
            Level::Trace => kit::mix(p.fg3, p.bg, 0.35),
        };
        crate::theme::readable(c, p.bg, p.fg, 3.0)
    }
}

fn level_word(w: &str) -> Option<Level> {
    const TABLE: &[(&str, Level)] = &[
        ("FATAL", Level::Error),
        ("CRITICAL", Level::Error),
        ("CRIT", Level::Error),
        ("ERROR", Level::Error),
        ("ERR", Level::Error),
        ("SEVERE", Level::Error),
        ("PANIC", Level::Error),
        ("EMERG", Level::Error),
        ("ALERT", Level::Error),
        ("WARN", Level::Warn),
        ("WARNING", Level::Warn),
        ("INFO", Level::Info),
        ("INFORMATION", Level::Info),
        ("NOTICE", Level::Info),
        ("DEBUG", Level::Debug),
        ("DBG", Level::Debug),
        ("FINE", Level::Debug),
        ("TRACE", Level::Trace),
        ("VERBOSE", Level::Trace),
        ("FINER", Level::Trace),
        ("FINEST", Level::Trace),
        // Serilog, zerolog and .NET console short forms.
        ("FTL", Level::Error),
        ("FAIL", Level::Error),
        ("WRN", Level::Warn),
        ("INF", Level::Info),
        ("DBUG", Level::Debug),
        ("TRC", Level::Trace),
        ("TRCE", Level::Trace),
        ("VRB", Level::Trace),
    ];
    TABLE.iter().find(|(n, _)| n.eq_ignore_ascii_case(w)).map(|(_, l)| *l)
}

/// The level of a JSON log object: "level" / "lvl" / "severity" / "levelname" / "@l" /
/// "log.level" as text, or pino's numbers (10 trace … 50 error, 60 fatal).
fn json_level(v: &serde_json::Value) -> Option<Level> {
    let m = v.as_object()?;
    let field = ["level", "lvl", "severity", "levelname", "log.level", "loglevel", "@l", "Level", "Severity", "LogLevel"]
        .iter()
        .find_map(|k| m.get(*k))
        .or_else(|| m.get("log").and_then(|l| l.get("level")))?;
    match field {
        serde_json::Value::String(s) => level_word(s.trim()),
        serde_json::Value::Number(n) => {
            let n = n.as_f64()?;
            Some(if n <= 10.0 {
                Level::Trace
            } else if n <= 20.0 {
                Level::Debug
            } else if n <= 30.0 {
                Level::Info
            } else if n <= 40.0 {
                Level::Warn
            } else {
                Level::Error
            })
        }
        _ => None,
    }
}

/// The level of a plain text line: an upper-case level word (`ERROR`, `WARN`…) or a marked one
/// in any case (`[info]`, `level=debug`, `<warn>`, `"error"`), or `[E]` / `E/Tag` (logcat), in
/// the first 300 bytes.
///
/// A web server access line has no level word: its status gives the level (see `http_status`), and
/// the words of the request itself (`?level=error`) are not looked at.
fn text_level(line: &str) -> Option<Level> {
    let t = line.trim_start();
    if let Some((lv, _)) = klog(t) {
        return Some(lv);
    }
    let http = http_status(t);
    let mut cut = t.len().min(300);
    while !t.is_char_boundary(cut) {
        cut -= 1;
    }
    let b = &t.as_bytes()[..cut];
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while i < b.len() {
        if !word(b[i]) {
            i += 1;
            continue;
        }
        let s = i;
        while i < b.len() && word(b[i]) {
            i += 1;
        }
        if let Some((_, lv)) = http.filter(|(request, _)| s > *request) {
            return Some(lv);
        }
        let w = &t[s..i];
        let before = if s > 0 { Some(b[s - 1]) } else { None };
        let after = b.get(i).copied();
        if w.len() == 1 {
            let lv = match w {
                "E" => Some(Level::Error),
                "W" => Some(Level::Warn),
                "I" => Some(Level::Info),
                "D" => Some(Level::Debug),
                "T" | "V" => Some(Level::Trace),
                _ => None,
            };
            let bracketed = before == Some(b'[') && after == Some(b']');
            let logcat = s == 0 && after == Some(b'/');
            if lv.is_some() && (bracketed || logcat) {
                return lv;
            }
            continue;
        }
        if let Some(lv) = level_word(w) {
            let upper = w.bytes().all(|c| c.is_ascii_uppercase());
            let marked = matches!(before, Some(b'[' | b'<' | b'=' | b'"' | b'\'')) || matches!(after, Some(b']' | b'>'));
            let lead = s == 0 && after == Some(b':');
            if upper || marked || lead {
                return Some(lv);
            }
        }
    }
    http.map(|h| h.1)
}

/// The level and time of a klog line (Kubernetes, etcd, glog): `E0501 10:00:00.123456 …`.
fn klog(t: &str) -> Option<(Level, Ts)> {
    let b = t.as_bytes();
    let lv = match b.first()? {
        b'E' | b'F' => Level::Error,
        b'W' => Level::Warn,
        b'I' => Level::Info,
        _ => return None,
    };
    if b.get(5) != Some(&b' ') {
        return None;
    }
    let (m, d) = (digits(b, 1, 2)?, digits(b, 3, 2)?);
    let at = 5 + b[5..].iter().take_while(|c| **c == b' ').count();
    let (ms, _, _) = time_at(b, at, false)?;
    let day = yearless_day(m, d, chrono::Local::now().date_naive())?;
    Some((lv, Ts { day: Some(day), ms }))
}

/// The level of an access log line (nginx, Apache: `"GET / HTTP/1.1" 502 …`) from its status, 5xx an
/// error and 4xx a warning, with the offset of the quote that opens the request.
fn http_status(t: &str) -> Option<(usize, Level)> {
    let v = t.find(" HTTP/")?;
    let b = t.as_bytes();
    let close = v + b[v..].iter().take(12).position(|c| *c == b'"')?;
    if b.get(close + 1) != Some(&b' ') || b.get(close + 5).is_some_and(|c| !c.is_ascii_whitespace()) {
        return None;
    }
    let open = t[..v].rfind('"')?;
    match digits(b, close + 2, 3)? {
        100..=399 => Some((open, Level::Info)),
        400..=499 => Some((open, Level::Warn)),
        500..=599 => Some((open, Level::Error)),
        _ => None,
    }
}

/// The level of a line (JSON object or text) and, for a JSON line, its pretty form.
pub fn analyze(line: &str) -> (Option<Level>, Option<String>) {
    let t = line.trim();
    if t.starts_with('{') && t.ends_with('}') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
            if v.is_object() {
                let lv = json_level(&v).or_else(|| text_level(line));
                return (lv, serde_json::to_string_pretty(&v).ok());
            }
        }
    }
    (text_level(line), None)
}

/// The level alone, as `analyze` finds it, without building the pretty JSON (the filter and the
/// histogram call this for every line of the file).
pub fn detect_level(line: &str) -> Option<Level> {
    let t = line.trim();
    if t.starts_with('{') && t.ends_with('}') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
            if v.is_object() {
                return json_level(&v).or_else(|| text_level(line));
            }
        }
    }
    text_level(line)
}

// ---------------------------------------------------------------------------------------------
// Timestamps

const DAY_MS: u32 = 86_400_000;

/// A time read from a log line: the day (days since 1 Jan of year 1, None for a time-only stamp
/// such as `12:04:05`) and the milliseconds into that day. Compared as written (no time zone).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Ts {
    pub day: Option<i32>,
    pub ms: u32,
}

impl Ts {
    /// A number that orders stamps of one file (time-only stamps count from day 0).
    pub fn key(self) -> i64 {
        self.day.unwrap_or(0) as i64 * DAY_MS as i64 + self.ms as i64
    }

    pub fn from_key(k: i64, dated: bool) -> Ts {
        Ts { day: dated.then(|| k.div_euclid(DAY_MS as i64) as i32), ms: k.rem_euclid(DAY_MS as i64) as u32 }
    }
}

/// Orders two stamps: by date and time when both have a date, else by the time of day.
pub fn ts_cmp(a: Ts, b: Ts) -> std::cmp::Ordering {
    match (a.day, b.day) {
        (Some(x), Some(y)) => (x, a.ms).cmp(&(y, b.ms)),
        _ => a.ms.cmp(&b.ms),
    }
}

/// `t` lies within `from ..= to` (a missing end is open).
pub fn ts_in(t: Ts, from: Option<Ts>, to: Option<Ts>) -> bool {
    from.is_none_or(|f| ts_cmp(t, f) != std::cmp::Ordering::Less) && to.is_none_or(|e| ts_cmp(t, e) != std::cmp::Ordering::Greater)
}

/// The stamp that holds after a line whose own stamp is `found`: a time of day alone after a dated
/// stamp takes that date (a log that prints the date once, then times), so it neither lands in
/// year 1 in the histogram nor matches a date range of another day. A time more than half a day
/// before the last one is past midnight: it takes the next date.
pub fn next_stamp(last: Option<Ts>, found: Option<Ts>) -> Option<Ts> {
    match (last, found) {
        (Some(Ts { day: Some(d), ms: last_ms }), Some(Ts { day: None, ms })) => {
            let d = if ms < last_ms.saturating_sub(DAY_MS / 2) { d + 1 } else { d };
            Some(Ts { day: Some(d), ms })
        }
        (_, Some(f)) => Some(f),
        (l, None) => l,
    }
}

/// `n` digits at `i`, exactly.
fn digits(b: &[u8], i: usize, n: usize) -> Option<u32> {
    let s = b.get(i..i + n)?;
    if !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(s.iter().fold(0u32, |a, &c| a * 10 + (c - b'0') as u32))
}

/// The day of a stamp without a year (syslog, klog), seen on `today`: this year, or last year when
/// that would be in the future (a December line read in January). One day of slack for time zones.
fn yearless_day(m: u32, d: u32, today: chrono::NaiveDate) -> Option<i32> {
    use chrono::Datelike;
    let y = today.year() as u32;
    day_number(y, m, d).filter(|n| *n <= today.num_days_from_ce() + 1).or_else(|| day_number(y - 1, m, d))
}

/// Days a log line can be from, 1970 to 2199. Others are placeholders in its text (`0001-01-01`,
/// `9999-12-31`), not its stamp.
fn log_day(day: i32) -> bool {
    (719_163..803_169).contains(&day)
}

fn day_number(y: u32, m: u32, d: u32) -> Option<i32> {
    use chrono::Datelike;
    chrono::NaiveDate::from_ymd_opt(y as i32, m, d).map(|x| x.num_days_from_ce())
}

/// `HH:MM:SS` (with `.fff` / `,fff`), or `HH:MM` when `short` is allowed: (ms of day, end, had seconds).
fn time_at(b: &[u8], i: usize, short: bool) -> Option<(u32, usize, bool)> {
    let h = digits(b, i, 2)?;
    if b.get(i + 2) != Some(&b':') {
        return None;
    }
    let m = digits(b, i + 3, 2)?;
    if h > 23 || m > 59 {
        return None;
    }
    let mut ms = (h * 3600 + m * 60) * 1000;
    let mut end = i + 5;
    let secs = b.get(end) == Some(&b':') && digits(b, end + 1, 2).is_some();
    if secs {
        let s = digits(b, end + 1, 2)?;
        if s > 60 {
            return None;
        }
        ms += s.min(59) * 1000;
        end += 3;
        if matches!(b.get(end), Some(b'.' | b',')) && b.get(end + 1).is_some_and(u8::is_ascii_digit) {
            let mut k = end + 1;
            let mut frac = 0u32;
            let mut n = 0;
            while k < b.len() && b[k].is_ascii_digit() {
                if n < 3 {
                    frac = frac * 10 + (b[k] - b'0') as u32;
                    n += 1;
                }
                k += 1;
            }
            while n < 3 {
                frac *= 10;
                n += 1;
            }
            ms += frac;
            end = k;
        }
    } else if !short {
        return None;
    }
    // Not part of a longer number.
    if b.get(end).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    Some((ms, end, secs))
}

/// `YYYY-MM-DD` (also `/` or `.`): (day, end).
fn date_at(b: &[u8], i: usize) -> Option<(i32, usize)> {
    let y = digits(b, i, 4)?;
    let sep = *b.get(i + 4)?;
    if !matches!(sep, b'-' | b'/' | b'.') || b.get(i + 7) != Some(&sep) {
        return None;
    }
    let (m, d) = (digits(b, i + 5, 2)?, digits(b, i + 8, 2)?);
    if b.get(i + 10).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    Some((day_number(y, m, d)?, i + 10))
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month_at(b: &[u8], i: usize) -> Option<u32> {
    let s = b.get(i..i + 3)?;
    let low: Vec<u8> = s.iter().map(|c| c.to_ascii_lowercase()).collect();
    MONTHS.iter().position(|m| m.as_bytes() == low.as_slice()).map(|k| k as u32 + 1)
}

/// The first timestamp in the first 160 bytes of a line, in one of the common forms:
/// ISO 8601 / RFC 3339 (`2024-05-01T10:00:00.123Z`, `2024-05-01 10:00:00,123`, `2024/05/01 …`),
/// Apache / nginx (`[01/May/2024:10:00:00 +0700]`), syslog (`May  1 10:00:00`, the latest such day), or a
/// time of day (`10:00:00.123`, or `10:00` at the start of the line).
/// A JSON line gives the stamp of its time field, wherever that is in the line.
pub fn parse_ts(line: &str) -> Option<Ts> {
    json_ts(line).or_else(|| text_ts(line))
}

/// The time field of a JSON log line: text in one of the formats above, or Unix time in seconds,
/// ms, µs or ns (pino, zap), shown in local time. It is often the last field, after a long message.
fn json_ts(line: &str) -> Option<Ts> {
    static FIELD: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r#"(?i)"(?:@?timestamp|time|ts|@t|datetime|date)"\s*:\s*(?:"([^"]{8,40})"|(\d{10,19})(?:\.(\d+))?\s*[,}])"#).unwrap());
    if !line.trim_start().starts_with('{') {
        return None;
    }
    FIELD.captures_iter(line).find_map(|c| {
        if let Some(text) = c.get(1) {
            return text_ts(text.as_str());
        }
        let whole = c.get(2)?.as_str();
        let n = whole.parse::<i64>().ok()?;
        epoch_ts(match whole.len() {
            10 => n * 1000 + c.get(3).map_or(0, |f| format!("{:0<3.3}", f.as_str()).parse().unwrap_or(0)),
            13 => n,
            16 => n / 1000,
            19 => n / 1_000_000,
            _ => return None,
        })
    })
}

/// Unix time in ms as a local stamp.
fn epoch_ts(ms: i64) -> Option<Ts> {
    use chrono::{Datelike, Timelike};
    let d = chrono::DateTime::from_timestamp_millis(ms)?.with_timezone(&chrono::Local);
    Some(Ts { day: Some(d.num_days_from_ce()), ms: d.num_seconds_from_midnight() * 1000 + ms.rem_euclid(1000) as u32 })
}

fn text_ts(line: &str) -> Option<Ts> {
    let lead = line.len() - line.trim_start().len();
    if let Some((_, ts)) = klog(&line[lead..]) {
        return Some(ts);
    }
    let b = &line.as_bytes()[..line.len().min(160)];
    let word = |c: u8| c.is_ascii_alphanumeric();
    // The end of a placeholder date: its time is no stamp either.
    let mut skip = 0;
    for i in 0..b.len() {
        if i < skip || (i > 0 && word(b[i - 1])) {
            continue;
        }
        let c = b[i];
        if c.is_ascii_digit() {
            if let Some((day, e)) = date_at(b, i) {
                let t = match b.get(e) {
                    Some(b'T' | b' ' | b'_') => time_at(b, e + 1, true),
                    _ => None,
                };
                if !log_day(day) {
                    skip = t.map_or(e, |x| x.1);
                    continue;
                }
                return Some(Ts { day: Some(day), ms: t.map_or(0, |x| x.0) });
            }
            // Apache: 01/May/2024:10:00:00
            if b.get(i + 2) == Some(&b'/') && b.get(i + 6) == Some(&b'/') && b.get(i + 11) == Some(&b':') {
                if let (Some(d), Some(m), Some(y)) = (digits(b, i, 2), month_at(b, i + 3), digits(b, i + 7, 4)) {
                    if let (Some(day), Some((ms, _, _))) = (day_number(y, m, d), time_at(b, i + 12, false)) {
                        if !log_day(day) {
                            skip = i + 20;
                            continue;
                        }
                        return Some(Ts { day: Some(day), ms });
                    }
                }
            }
            if let Some((ms, _, _)) = time_at(b, i, i == lead) {
                return Some(Ts { day: None, ms });
            }
        } else if c.is_ascii_alphabetic() {
            // syslog: May  1 10:00:00
            if let Some(m) = month_at(b, i).filter(|_| !b.get(i + 3).is_some_and(|c| word(*c))) {
                let mut j = i + 3;
                while b.get(j) == Some(&b' ') {
                    j += 1;
                }
                let dlen = if b.get(j + 1).is_some_and(u8::is_ascii_digit) { 2 } else { 1 };
                if j > i + 3 && b.get(j + dlen) == Some(&b' ') {
                    if let (Some(d), Some((ms, _, _))) = (digits(b, j, dlen), time_at(b, j + dlen + 1, false)) {
                        if let Some(day) = yearless_day(m, d, chrono::Local::now().date_naive()) {
                            return Some(Ts { day: Some(day), ms });
                        }
                    }
                }
            }
        }
    }
    None
}

/// A typed bound of the time range: `2024-05-01`, `2024-05-01 10:00`, `2024-05-01T10:00:00.5`,
/// `10:00`, `10:00:30`. Parts left out are the start of the period for `from` and its end for
/// `to` (`to` = `10:00` means up to 10:00:59.999). Empty: no bound. Err: not a time.
pub fn parse_bound(s: &str, end: bool) -> Result<Option<Ts>, ()> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let b = s.as_bytes();
    let (day, rest) = match date_at(b, 0) {
        Some((d, e)) => (Some(d), e),
        None => (None, 0),
    };
    let mut i = rest;
    if day.is_some() && i < b.len() {
        if !matches!(b[i], b'T' | b' ') {
            return Err(());
        }
        i += 1;
    }
    if i >= b.len() {
        return match day {
            Some(d) => Ok(Some(Ts { day: Some(d), ms: if end { DAY_MS - 1 } else { 0 } })),
            None => Err(()),
        };
    }
    let (ms, e, secs) = time_at(b, i, true).ok_or(())?;
    if e != b.len() {
        return Err(());
    }
    let frac = s[i..].contains(['.', ',']);
    let pad = if !end || frac { 0 } else if secs { 999 } else { 59_999 };
    Ok(Some(Ts { day, ms: ms + pad }))
}

/// A stamp as text: `2024-05-01 10:00:00` (with `.123` when it has milliseconds), or the time alone.
pub fn fmt_ts(t: Ts) -> String {
    let (h, m, s, f) = (t.ms / 3_600_000, t.ms / 60_000 % 60, t.ms / 1000 % 60, t.ms % 1000);
    let time = if f > 0 { format!("{h:02}:{m:02}:{s:02}.{f:03}") } else { format!("{h:02}:{m:02}:{s:02}") };
    match t.day.and_then(chrono::NaiveDate::from_num_days_from_ce_opt) {
        Some(d) => format!("{} {time}", d.format("%Y-%m-%d")),
        None => time,
    }
}

/// The stamp `ms` before `t` (a time of day alone stops at midnight).
fn back_from(t: Ts, ms: i64) -> Ts {
    Ts::from_key((t.key() - ms).max(0), t.day.is_some())
}

/// The time from `a` to `b` in ms: both dated, or both times of day (then a later line with an
/// earlier time is taken as the next day). None when one has a date and the other does not.
pub fn ts_delta(a: Ts, b: Ts) -> Option<i64> {
    match (a.day, b.day) {
        (Some(_), Some(_)) => Some(b.key() - a.key()),
        (None, None) => Some((b.ms as i64 - a.ms as i64).rem_euclid(DAY_MS as i64)),
        _ => None,
    }
}

/// A duration, short: `850 ms`, `12.345 s`, `3 min 05 s`, `2 h 07 min`, `3 d 04 h` (a minus sign
/// before it when negative).
pub fn fmt_dur(ms: i64) -> String {
    let sign = if ms < 0 { "-" } else { "" };
    let a = ms.unsigned_abs();
    let body = if a < 1000 {
        format!("{a} ms")
    } else if a < 60_000 {
        format!("{}.{:03} s", a / 1000, a % 1000)
    } else if a < 3_600_000 {
        format!("{} min {:02} s", a / 60_000, a / 1000 % 60)
    } else if a < 86_400_000 {
        format!("{} h {:02} min", a / 3_600_000, a / 60_000 % 60)
    } else {
        format!("{} d {:02} h", a / 86_400_000, a / 3_600_000 % 24)
    };
    format!("{sign}{body}")
}

// ---------------------------------------------------------------------------------------------
// Level histogram over time

/// Line counts by level (indexed like `LEVELS`, then "no level") in time buckets of `res` ms.
/// The buckets grow (×10) when there would be too many, so memory stays small for any file.
#[derive(Clone, Debug, PartialEq)]
pub struct Hist {
    pub res: i64,
    pub buckets: std::collections::BTreeMap<i64, [u32; 6]>,
    /// Lines before the first timestamp (once there are dates: before the first date).
    pub no_ts: u64,
    /// The stamps have dates (else they are times of day).
    pub dated: bool,
}

const HIST_MAX_BUCKETS: usize = 4000;

impl Default for Hist {
    fn default() -> Self {
        Hist { res: 1000, buckets: Default::default(), no_ts: 0, dated: false }
    }
}

impl Hist {
    pub fn add(&mut self, t: Ts, level: Option<Level>) {
        self.add_n(t, level.map_or(5, |l| l as usize), 1);
    }

    /// Adds `other` (counted over other lines) to this one.
    pub fn merge(&mut self, other: Hist) {
        self.no_ts += other.no_ts;
        for (k, c) in other.buckets {
            let t = Ts::from_key(k * other.res, other.dated);
            for (j, n) in c.into_iter().enumerate() {
                if n > 0 {
                    self.add_n(t, j, n);
                }
            }
        }
    }

    fn add_n(&mut self, t: Ts, slot: usize, n: u32) {
        if t.day.is_some() && !self.dated {
            // Times of day seen before the first date have no place on a line of dates.
            self.no_ts += std::mem::take(&mut self.buckets).values().flatten().map(|n| *n as u64).sum::<u64>();
            self.res = 1000;
            self.dated = true;
        } else if t.day.is_none() && self.dated {
            self.no_ts += n as u64;
            return;
        }
        let k = t.key().div_euclid(self.res);
        self.buckets.entry(k).or_default()[slot.min(5)] += n;
        while self.buckets.len() > HIST_MAX_BUCKETS {
            let mut merged: std::collections::BTreeMap<i64, [u32; 6]> = Default::default();
            for (k, c) in std::mem::take(&mut self.buckets) {
                let e = merged.entry(k.div_euclid(10)).or_default();
                for j in 0..6 {
                    e[j] += c[j];
                }
            }
            self.buckets = merged;
            self.res *= 10;
        }
    }

    /// The first and last stamp seen (to bucket precision).
    pub fn span(&self) -> Option<(i64, i64)> {
        Some((*self.buckets.keys().next()? * self.res, (*self.buckets.keys().next_back()? + 1) * self.res))
    }

    /// The counts in at most `n` equal columns from the first to the last stamp: (start key, column
    /// width in ms, columns). A column holds whole buckets: narrower ones left empty stripes.
    pub fn columns(&self, n: usize) -> Option<(i64, i64, Vec<[u32; 6]>)> {
        let (a, b) = self.span()?;
        let n = n.max(1);
        let span = (b - a) / self.res;
        let per = (span + n as i64 - 1) / n as i64;
        let n = ((span + per - 1) / per) as usize;
        let w = per * self.res;
        let mut cols = vec![[0u32; 6]; n];
        for (k, c) in &self.buckets {
            let i = (((k * self.res) - a) / w).clamp(0, n as i64 - 1) as usize;
            for j in 0..6 {
                cols[i][j] += c[j];
            }
        }
        Some((a, w, cols))
    }
}

// ---------------------------------------------------------------------------------------------
// Filter

#[derive(Clone, PartialEq, Debug)]
pub struct FilterSpec {
    pub query: String,
    /// Lines matching this are hidden (same regex / case switches as `query`), e.g. health checks.
    pub exclude: String,
    pub regex: bool,
    pub case: bool,
    /// Indexed like `LEVELS`.
    pub levels: [bool; 5],
    /// The time range: lines stamped outside it are left out (a line without a stamp goes with
    /// the last stamped line before it).
    pub from: Option<Ts>,
    pub to: Option<Ts>,
    /// Lines shown around every match (like `grep -C`), so a hit inside a stack trace comes
    /// with the lines above and below it. Not a filter by itself.
    pub context: u64,
}

impl Default for FilterSpec {
    fn default() -> Self {
        FilterSpec { query: String::new(), exclude: String::new(), regex: false, case: false, levels: [true; 5], from: None, to: None, context: 0 }
    }
}

/// The context choices offered (lines before and after every match).
const CONTEXT_STEPS: [u64; 6] = [0, 1, 2, 3, 5, 10];

/// Adds context lines around the matches of lines tested in order: each tested line goes through
/// `feed`, which pushes the lines to show (the `n` lines before a match that are not shown yet,
/// the match, then up to `n` lines after it) in ascending order, each once.
pub struct Context {
    n: u64,
    /// The last line pushed.
    last: Option<u64>,
    /// Lines still to push after the last match.
    after: u64,
}

impl Context {
    pub fn new(n: u64) -> Context {
        Context { n, last: None, after: 0 }
    }

    /// The lines not shown yet that go before `line` when it matches (the lines fed so far
    /// must all be before `line`).
    pub fn before(&self, line: u64) -> std::ops::Range<u64> {
        let from = line.saturating_sub(self.n);
        let from = self.last.map_or(from, |l| from.max(l + 1));
        from.min(line)..line
    }

    pub fn feed(&mut self, line: u64, hit: bool, out: &mut Vec<u64>) {
        if hit {
            out.extend(self.before(line));
            out.push(line);
            self.last = Some(line);
            self.after = self.n;
        } else if self.after > 0 {
            self.after -= 1;
            out.push(line);
            self.last = Some(line);
        }
    }

    /// The next line is shown as context whatever it holds.
    pub fn wants_next(&self) -> bool {
        self.after > 0
    }
}

impl FilterSpec {
    pub fn active(&self) -> bool {
        !self.query.is_empty() || !self.exclude.is_empty() || self.levels.iter().any(|l| !l) || self.from.is_some() || self.to.is_some()
    }
}

/// Tests lines one after the other. A line without a level takes the level of the last line
/// that had one, so the stack trace under an ERROR stays with it.
#[derive(Clone)]
pub struct Matcher {
    re: Option<Regex>,
    /// Lines matching this are left out.
    ex: Option<Regex>,
    levels: [bool; 5],
    last: Option<Level>,
    from: Option<Ts>,
    to: Option<Ts>,
    last_ts: Option<Ts>,
    /// Context lines around every match (used by the filter worker, not by `test`).
    context: u64,
}

impl Matcher {
    pub fn new(spec: &FilterSpec) -> Result<Matcher, String> {
        let re = spec_pattern(spec, &spec.query)?;
        let ex = spec_pattern(spec, &spec.exclude)?;
        Ok(Matcher { re, ex, levels: spec.levels, last: None, from: spec.from, to: spec.to, last_ts: None, context: spec.context })
    }

    pub fn test(&mut self, line: &str) -> bool {
        // With every level on, the level cannot leave a line out: skip finding it (it parses
        // every JSON line).
        let level_ok = self.levels.iter().all(|on| *on) || {
            let own = detect_level(line);
            if own.is_some() {
                self.last = own;
            }
            own.or(self.last).is_none_or(|l| self.levels[l as usize])
        };
        let mut time_ok = true;
        if self.from.is_some() || self.to.is_some() {
            self.last_ts = next_stamp(self.last_ts, parse_ts(line));
            // Lines before the first stamp are left out once a range is set.
            time_ok = self.last_ts.is_some_and(|t| ts_in(t, self.from, self.to));
        }
        level_ok && time_ok && self.re.as_ref().is_none_or(|r| r.is_match(line)) && !self.ex.as_ref().is_some_and(|r| r.is_match(line))
    }

    /// Like `test`, but leaves the carried level alone (for a line that may still grow).
    pub fn peek(&mut self, line: &str) -> bool {
        let (saved, saved_ts) = (self.last, self.last_ts);
        let ok = self.test(line);
        self.last = saved;
        self.last_ts = saved_ts;
        ok
    }
}

/// The regex of one text box of the filter (`query` or `exclude`): literal text unless the regex
/// switch is on, case-insensitive unless the case switch is on. None when the box is empty.
pub fn spec_pattern(spec: &FilterSpec, text: &str) -> Result<Option<Regex>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let pat = if spec.regex { text.to_string() } else { regex::escape(text) };
    RegexBuilder::new(&pat).case_insensitive(!spec.case).size_limit(8 << 20).build().map(Some).map_err(|e| e.to_string())
}

/// Byte ranges of the text matches in `s`, for highlighting.
fn match_ranges(re: &Regex, s: &str) -> Vec<(usize, usize)> {
    re.find_iter(s).filter(|m| m.end() > m.start()).map(|m| (m.start(), m.end())).take(200).collect()
}

/// Line numbers (0-based) of `lines` that pass `spec`.
pub fn filter_lines(lines: &[&str], spec: &FilterSpec) -> Result<Vec<u64>, String> {
    let mut m = Matcher::new(spec)?;
    Ok(lines.iter().enumerate().filter(|(_, l)| m.test(l)).map(|(i, _)| i as u64).collect())
}

#[derive(Default)]
struct FilterOut {
    /// Shown complete lines (the matches and their context lines), ascending.
    matches: Vec<u64>,
    /// The matching complete lines when context lines are shown too (else `matches` holds
    /// exactly the matches and this stays empty).
    hits: Vec<u64>,
    /// Context lines are shown: `hits` is in use.
    with_context: bool,
    /// The last line, still without a line break, when it is shown.
    tail: Option<u64>,
    /// The shown last line matches (it is not only context).
    tail_hit: bool,
    /// How many lines at the end of `matches` are only the context before a matching
    /// unfinished last line: they go again when that line is tested for good.
    provisional: usize,
    /// Lines tested so far.
    done: u64,
    /// The index generation these results belong to.
    generation: u64,
    /// The whole file has been tested at least once.
    caught_up: bool,
    /// The file cannot be read (the worker goes on trying): the results are not complete.
    error: Option<String>,
    /// Lines longer than `MAX_LINE_READ`, of which only the start was tested; and whether the
    /// unfinished last line is one.
    long: u64,
    tail_long: bool,
}

impl FilterOut {
    fn rows(&self) -> u64 {
        self.matches.len() as u64 + self.tail.is_some() as u64
    }

    fn line(&self, row: u64) -> Option<u64> {
        self.matches.get(row as usize).copied().or(if row == self.matches.len() as u64 { self.tail } else { None })
    }

    /// The row of `line`, or of the first match after it.
    fn row_of(&self, line: u64) -> u64 {
        let r = self.matches.partition_point(|&l| l < line) as u64;
        if r == self.matches.len() as u64 && self.tail.is_none() { r.saturating_sub(1) } else { r }
    }

    fn contains(&self, line: u64) -> bool {
        self.tail == Some(line) || self.matches.binary_search(&line).is_ok()
    }

    /// The matching complete lines (without context lines).
    fn hit_lines(&self) -> &[u64] {
        if self.with_context { &self.hits } else { &self.matches }
    }

    /// Matching lines, the unfinished last one included.
    fn hit_count(&self) -> u64 {
        self.hit_lines().len() as u64 + (self.tail.is_some() && self.tail_hit) as u64
    }

    /// `line` matches (it is not only shown as context).
    fn is_hit(&self, line: u64) -> bool {
        (self.tail == Some(line) && self.tail_hit) || self.hit_lines().binary_search(&line).is_ok()
    }

    /// Every matching line, ascending (for stepping from match to match).
    fn all_hits(&self) -> Vec<u64> {
        self.hit_lines().iter().copied().chain(self.tail.filter(|_| self.tail_hit)).collect()
    }

    /// Shown rows for `line` and the lines after it (the unfinished last one included).
    fn rows_from(&self, line: u64) -> u64 {
        let before = self.matches.partition_point(|&l| l < line) as u64;
        self.matches.len() as u64 - before + self.tail.is_some_and(|t| t >= line) as u64
    }

    /// Shown rows for the lines `a..=b`.
    fn rows_between(&self, a: u64, b: u64) -> u64 {
        self.rows_from(a) - self.rows_from(b.saturating_add(1))
    }

    /// Which match `line` is, counted from 1 (None when it does not match).
    fn hit_no(&self, line: u64) -> Option<u64> {
        self.is_hit(line).then(|| self.hit_lines().partition_point(|&l| l < line) as u64 + 1)
    }

    /// Replaces the provisional lines at the end of `matches` with `lines`; tells whether they
    /// changed.
    fn set_provisional(&mut self, lines: &[u64]) -> bool {
        let keep = self.matches.len() - self.provisional;
        let changed = self.matches[keep..] != *lines;
        self.matches.truncate(keep);
        self.matches.extend_from_slice(lines);
        self.provisional = lines.len();
        changed
    }
}

struct FilterJob {
    cancel: Arc<AtomicBool>,
    out: Arc<Mutex<FilterOut>>,
    /// The worker, woken on drop so a parked one sees the cancel and ends.
    thread: Option<std::thread::Thread>,
}

impl Drop for FilterJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }
}

fn filter_worker(path: PathBuf, sh: Arc<Shared>, mut m: Matcher, cancel: Arc<AtomicBool>, out: Arc<Mutex<FilterOut>>, ctx: egui::Context) {
    let fresh = m.clone();
    let new_cx = || (fresh.context > 0).then(|| Context::new(fresh.context));
    let mut cx = new_cx();
    let mut generation = u64::MAX;
    let mut next = 0u64;
    let mut file: Option<File> = None;
    let mut last_paint = Instant::now();
    // A failed read: nothing advances, the file is opened again, and the error shows if it goes on.
    let failed = |fails: &mut u32, e: std::io::Error| {
        *fails += 1;
        let mut o = out.lock().unwrap();
        o.caught_up = false;
        if *fails >= FAILS_SHOWN && o.error.is_none() {
            o.error = Some(e.to_string());
            ctx.request_repaint();
        }
        drop(o);
        sh.idle(POLL);
    };
    let mut fails = 0u32;
    let stopped = || cancel.load(Ordering::Relaxed) || sh.stop.load(Ordering::Relaxed);
    let _reg = sh.register();
    while !stopped() {
        // Take the offsets of a batch of complete lines under the lock, read them without it.
        let (enc, offs, tail, indexing) = {
            let ix = sh.index.read().unwrap();
            if ix.generation != generation {
                generation = ix.generation;
                next = 0;
                m = fresh.clone();
                cx = new_cx();
                file = File::open(&path).ok();
                *out.lock().unwrap() = FilterOut { generation, with_context: cx.is_some(), ..Default::default() };
            }
            let complete = ix.complete();
            let mut end = (next + 50_000).min(complete);
            // Keep the span read at once small (but at least one line).
            if end > next {
                let base = ix.starts[next as usize];
                let lim = ix.starts[next as usize + 1..=end as usize].partition_point(|&s| s - base <= FILTER_SPAN) as u64;
                end = next + lim.max(1);
            }
            let offs = if end > next { ix.starts[next as usize..=end as usize].to_vec() } else { Vec::new() };
            let tail = if ix.lines() > complete { ix.range(complete).map(|r| (complete, r)) } else { None };
            (ix.enc, offs, tail, ix.indexing)
        };
        let Some(f) = file.as_mut() else {
            match File::open(&path) {
                Ok(f) => file = Some(f),
                Err(e) => failed(&mut fails, e),
            }
            continue;
        };
        if offs.len() >= 2 {
            let texts = match read_batch(f, enc, &offs) {
                Ok(t) => t,
                Err(e) => {
                    file = None;
                    failed(&mut fails, e);
                    continue;
                }
            };
            fails = 0;
            // The matches, and (with context) the lines to show.
            let mut found = Vec::new();
            let mut shown = Vec::new();
            for (k, text) in texts.iter().enumerate() {
                let (line, hit) = (next + k as u64, m.test(text));
                if hit {
                    found.push(line);
                }
                if let Some(c) = cx.as_mut() {
                    c.feed(line, hit, &mut shown);
                }
            }
            next += offs.len() as u64 - 1;
            let long = offs.windows(2).filter(|w| w[1] - w[0] > MAX_LINE_READ).count() as u64;
            let mut o = out.lock().unwrap();
            o.long += long;
            // The context shown before the unfinished last line goes: `shown` has it again if
            // that line (now complete) still matches.
            o.set_provisional(&[]);
            if cx.is_some() {
                o.hits.extend(found);
                o.matches.extend(shown);
            } else {
                o.matches.extend(found);
            }
            o.tail = None;
            o.tail_hit = false;
            o.done = next;
            o.error = None;
            drop(o);
            if last_paint.elapsed() > Duration::from_millis(150) {
                last_paint = Instant::now();
                ctx.request_repaint();
            }
            continue;
        }
        // Caught up: test the unfinished last line without making it final. It is shown when it
        // matches, or as context after the last match.
        let last = match tail.filter(|_| !indexing).map(|(line, r)| read_range(f, enc, r).map(|t| (line, t.0, t.1))).transpose() {
            Ok(l) => l,
            Err(e) => {
                file = None;
                failed(&mut fails, e);
                continue;
            }
        };
        fails = 0;
        let tail_long = last.as_ref().is_some_and(|l| l.2);
        let tail_state = last.and_then(|(line, text, _)| {
            let hit = m.peek(&text);
            (hit || cx.as_ref().is_some_and(|c| c.wants_next())).then_some((line, hit))
        });
        let (tail_line, tail_hit) = (tail_state.map(|t| t.0), tail_state.is_some_and(|t| t.1));
        // A matching last line comes with the lines before it too, for now.
        let before: Vec<u64> = match (tail_state, cx.as_ref()) {
            (Some((line, true)), Some(c)) => c.before(line).collect(),
            _ => Vec::new(),
        };
        let mut o = out.lock().unwrap();
        let moved = o.set_provisional(&before);
        let changed = moved || o.tail != tail_line || o.tail_hit != tail_hit || o.caught_up == indexing;
        let changed = changed || o.error.is_some() || o.tail_long != tail_long;
        o.error = None;
        o.tail_long = tail_long;
        o.tail = tail_line;
        o.tail_hit = tail_hit;
        o.caught_up = !indexing;
        drop(o);
        if changed {
            ctx.request_repaint();
        }
        sh.idle(POLL);
    }
}

#[derive(Default)]
struct HistOut {
    hist: Hist,
    /// Lines counted so far.
    done: u64,
    generation: u64,
    caught_up: bool,
    /// See `FilterOut::error`.
    error: Option<String>,
}

struct HistJob {
    cancel: Arc<AtomicBool>,
    out: Arc<Mutex<HistOut>>,
    /// The worker, woken on drop so a parked one sees the cancel and ends.
    thread: Option<std::thread::Thread>,
}

impl Drop for HistJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }
}

/// Counts every complete line by level and time (a line without a stamp or a level takes the
/// last one seen, as the filter does), following the file as it grows.
fn hist_worker(path: PathBuf, sh: Arc<Shared>, cancel: Arc<AtomicBool>, out: Arc<Mutex<HistOut>>, ctx: egui::Context) {
    let mut generation = u64::MAX;
    let mut next = 0u64;
    let mut file: Option<File> = None;
    let (mut last_lv, mut last_ts): (Option<Level>, Option<Ts>) = (None, None);
    let mut last_paint = Instant::now();
    // A failed read: nothing advances, the file is opened again, and the error shows if it goes on.
    let failed = |fails: &mut u32, e: std::io::Error| {
        *fails += 1;
        let mut o = out.lock().unwrap();
        o.caught_up = false;
        if *fails >= FAILS_SHOWN && o.error.is_none() {
            o.error = Some(e.to_string());
            ctx.request_repaint();
        }
        drop(o);
        sh.idle(POLL);
    };
    let mut fails = 0u32;
    let stopped = || cancel.load(Ordering::Relaxed) || sh.stop.load(Ordering::Relaxed);
    let _reg = sh.register();
    while !stopped() {
        let (enc, offs, indexing) = {
            let ix = sh.index.read().unwrap();
            if ix.generation != generation {
                generation = ix.generation;
                next = 0;
                (last_lv, last_ts) = (None, None);
                file = File::open(&path).ok();
                *out.lock().unwrap() = HistOut { generation, ..Default::default() };
            }
            let complete = ix.complete();
            let mut end = (next + 50_000).min(complete);
            if end > next {
                let base = ix.starts[next as usize];
                let lim = ix.starts[next as usize + 1..=end as usize].partition_point(|&s| s - base <= FILTER_SPAN) as u64;
                end = next + lim.max(1);
            }
            let offs = if end > next { ix.starts[next as usize..=end as usize].to_vec() } else { Vec::new() };
            (ix.enc, offs, ix.indexing)
        };
        let Some(f) = file.as_mut() else {
            match File::open(&path) {
                Ok(f) => file = Some(f),
                Err(e) => failed(&mut fails, e),
            }
            continue;
        };
        if offs.len() >= 2 {
            // As much of each line as the filter reads: a JSON line has its time at the end, and
            // cut short it is no JSON at all.
            let texts = match read_batch(f, enc, &offs) {
                Ok(t) => t,
                Err(e) => {
                    file = None;
                    failed(&mut fails, e);
                    continue;
                }
            };
            fails = 0;
            let mut part = Hist::default();
            for text in &texts {
                let lv = detect_level(text);
                if lv.is_some() {
                    last_lv = lv;
                }
                last_ts = next_stamp(last_ts, parse_ts(text));
                match last_ts {
                    Some(t) => part.add(t, lv.or(last_lv)),
                    None => part.no_ts += 1,
                }
            }
            next += offs.len() as u64 - 1;
            let mut o = out.lock().unwrap();
            o.hist.merge(part);
            o.done = next;
            o.error = None;
            drop(o);
            if last_paint.elapsed() > Duration::from_millis(250) {
                last_paint = Instant::now();
                ctx.request_repaint();
            }
            continue;
        }
        let mut o = out.lock().unwrap();
        let changed = o.caught_up == indexing || o.error.is_some();
        o.error = None;
        o.caught_up = !indexing;
        drop(o);
        if changed {
            ctx.request_repaint();
        }
        sh.idle(POLL);
    }
}

// ---------------------------------------------------------------------------------------------
// Saved settings

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    #[serde(default)]
    recent: Vec<String>,
    #[serde(default)]
    wrap: bool,
    #[serde(default)]
    highlight: bool,
    #[serde(default)]
    rules: Vec<HlRule>,
    /// The level histogram is shown.
    #[serde(default)]
    hist: bool,
    /// Bookmarked lines (0-based) per file path, most recently used file first.
    #[serde(default)]
    marks: Vec<(String, Vec<u64>)>,
    /// Context lines around the filter matches.
    #[serde(default)]
    context: u64,
    /// Filter texts used before, most recent first.
    #[serde(default)]
    queries: Vec<SavedQuery>,
}

/// A filter from the history. What is None was not kept by earlier versions: picking such an entry
/// leaves that part as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedQuery {
    pub q: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub exclude: Option<String>,
    #[serde(default)]
    pub case: Option<bool>,
    #[serde(default)]
    pub levels: Option<[bool; 5]>,
}

impl SavedQuery {
    fn of(s: &FilterSpec) -> SavedQuery {
        SavedQuery { q: s.query.clone(), regex: s.regex, exclude: Some(s.exclude.clone()), case: Some(s.case), levels: Some(s.levels) }
    }

    fn put(&self, s: &mut FilterSpec) {
        s.query = self.q.clone();
        s.regex = self.regex;
        if let Some(x) = &self.exclude {
            s.exclude = x.clone();
        }
        s.case = self.case.unwrap_or(s.case);
        s.levels = self.levels.unwrap_or(s.levels);
    }

    /// Whether picking it would change nothing.
    fn is_set(&self, s: &FilterSpec) -> bool {
        let mut n = s.clone();
        self.put(&mut n);
        n == *s
    }

    fn excluded(&self) -> &str {
        self.exclude.as_deref().unwrap_or("")
    }

    /// What it holds besides the text, in short: "− healthcheck · Aa · ERROR WARN".
    fn extras(&self) -> String {
        let mut v = Vec::new();
        if !self.excluded().is_empty() {
            v.push(format!("− {}", self.excluded()));
        }
        if self.case == Some(true) {
            v.push("Aa".to_string());
        }
        if let Some(l) = self.levels.filter(|l| l.contains(&false)) {
            let on: Vec<&str> = LEVELS.iter().zip(l).filter(|x| x.1).map(|x| x.0.name()).collect();
            v.push(if on.is_empty() { "–".to_string() } else { on.join(" ") });
        }
        v.join(" · ")
    }
}

/// Filter texts kept in the history.
const MAX_QUERIES: usize = 20;

/// Puts a filter first in the history (the same texts, shown and excluded, are kept once, with the
/// latest switches).
pub fn push_query(list: &mut Vec<SavedQuery>, s: SavedQuery) {
    // Spaces are kept: "ERROR " is a different filter from "ERROR".
    if s.q.trim().is_empty() {
        return;
    }
    list.retain(|o| o.q != s.q || o.excluded() != s.excluded());
    list.insert(0, s);
    list.truncate(MAX_QUERIES);
}

/// A highlight rule: every match of `pattern` (a regex, case-insensitive) gets `color` behind it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HlRule {
    pub pattern: String,
    pub color: [u8; 3],
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

/// Compiles the enabled rules; a rule that does not compile gives its error at its index.
pub fn compile_rules(rules: &[HlRule]) -> (Vec<(Regex, Color32)>, Vec<Option<String>>) {
    let mut out = Vec::new();
    let errs = rules
        .iter()
        .map(|r| {
            if r.pattern.is_empty() {
                return None;
            }
            match RegexBuilder::new(&r.pattern).case_insensitive(true).size_limit(2 << 20).build() {
                Ok(re) => {
                    if r.on {
                        out.push((re, Color32::from_rgb(r.color[0], r.color[1], r.color[2])));
                    }
                    None
                }
                Err(e) => Some(e.to_string()),
            }
        })
        .collect();
    (out, errs)
}

/// Splits `0..len` into runs by which layer covers them: `layers[0]` wins over `layers[1]` and so
/// on. Each run is (start, end, layer); `None` is plain text. Ranges must lie on char boundaries
/// (regex matches do), and so do the runs.
pub fn paint_runs(len: usize, layers: &[Vec<(usize, usize)>]) -> Vec<(usize, usize, Option<usize>)> {
    let mut owner: Vec<Option<usize>> = vec![None; len];
    for (k, ranges) in layers.iter().enumerate().rev() {
        for &(s, e) in ranges {
            for o in &mut owner[s.min(len)..e.min(len)] {
                *o = Some(k);
            }
        }
    }
    let mut out: Vec<(usize, usize, Option<usize>)> = Vec::new();
    for (i, o) in owner.into_iter().enumerate() {
        match out.last_mut() {
            Some(last) if last.2 == o => last.1 = i + 1,
            _ => out.push((i, i + 1, o)),
        }
    }
    out
}

/// The next (or previous) bookmark after `cur`, wrapping around; the first (last) without a cursor.
pub fn step_mark(marks: &BTreeSet<u64>, cur: Option<u64>, fwd: bool) -> Option<u64> {
    match (cur, fwd) {
        (Some(c), true) => marks.range(c + 1..).next().or(marks.iter().next()).copied(),
        (Some(c), false) => marks.range(..c).next_back().or(marks.iter().next_back()).copied(),
        (None, true) => marks.iter().next().copied(),
        (None, false) => marks.iter().next_back().copied(),
    }
}

/// Stores the bookmarks of `path` first in `list` (dropped when empty), keeping at most
/// `MAX_MARK_FILES` files and `MAX_MARKS` lines each.
fn store_marks(list: &mut Vec<(String, Vec<u64>)>, path: &str, marks: &BTreeSet<u64>) {
    list.retain(|(p, _)| !p.eq_ignore_ascii_case(path));
    if !marks.is_empty() {
        list.insert(0, (path.to_string(), marks.iter().copied().take(MAX_MARKS).collect()));
    }
    list.truncate(MAX_MARK_FILES);
}

/// Ready-made rules offered when the list is empty.
fn sample_rules() -> Vec<HlRule> {
    vec![
        HlRule { pattern: r"\b\d{1,3}(\.\d{1,3}){3}\b".into(), color: [0x3b, 0x8e, 0xd8], on: true },
        HlRule { pattern: r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b".into(), color: [0x89, 0x57, 0xe5], on: true },
        HlRule { pattern: r"\b(timeout|refused|denied|exception)\b".into(), color: [0xe5, 0x53, 0x4b], on: true },
        HlRule { pattern: r"\b\d+(\.\d+)?\s?ms\b".into(), color: [0x5f, 0xb7, 0x60], on: true },
    ]
}

/// The lines an export writes.
enum Rows {
    /// The filter's, by byte range.
    Ranges(Vec<(u64, u64)>),
    /// Every line of the index as it was: `lines` of them, ending at `end`. They are taken from the
    /// index bit by bit: a list of 100 million ranges would be 1.6 GB.
    All { sh: Arc<Shared>, generation: u64, lines: u64, end: u64 },
}

impl Rows {
    fn len(&self) -> usize {
        match self {
            Rows::Ranges(v) => v.len(),
            Rows::All { lines, .. } => *lines as usize,
        }
    }

    /// The ranges of at most `EXPORT_ROWS` lines from the `from`-th on (none: past the end).
    fn batch(&self, from: usize, sig: &FileSig, src: &mut File) -> std::io::Result<Vec<(u64, u64)>> {
        let to = (from + EXPORT_ROWS).min(self.len());
        match self {
            Rows::Ranges(v) => Ok(v[from..to].to_vec()),
            Rows::All { sh, generation, end, .. } => {
                let ix = sh.index.read().unwrap();
                if ix.generation == *generation {
                    return Ok((from as u64..to as u64).filter_map(|l| ix.range(l)).map(|(s, e)| (s, e.min(*end))).collect());
                }
                drop(ix);
                // The index is of another file now.
                sig.check(src)?;
                Err(std::io::Error::other(t("File đã bị thay thế trong lúc đang đọc: hãy thử lại")))
            }
        }
    }
}

/// Writes the lines `rows` of `src` (the file `sig` was taken from) to `dest`, one per line ending in
/// "\n": UTF-8 lines are copied as they are, UTF-16 lines are written as UTF-8. Whole lines, however
/// long. Stops early (with an error) when `cancel` is set, and gives an error when `src` was
/// overwritten since it was indexed, before or during the export.
/// The lines go to a new temporary file beside `dest` (never one that is already there: a fixed
/// name could be the very log being read) that replaces it only once complete: a failed
/// or cancelled export leaves no half file, and an existing `dest` stays as it was.
fn export_rows(src: &mut File, sig: &FileSig, enc: Enc, rows: &Rows, dest: &Path, cancel: &AtomicBool) -> std::io::Result<usize> {
    sig.check(src)?;
    let base = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    let mut n = 0;
    let (tmp, file) = loop {
        let mut name = base.clone();
        name.push(format!(".{}-{n}.part", std::process::id()));
        let tmp = dest.with_file_name(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    };
    let res = write_lines(src, sig, enc, rows, file, cancel).and_then(|n| {
        sig.check(src)?;
        std::fs::rename(&tmp, dest).map(|_| n)
    });
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Lines an export looks up at once.
const EXPORT_ROWS: usize = 4096;
/// Bytes an export copies at once (even, so UTF-16 units are never split).
const EXPORT_CHUNK: usize = 1 << 20;

/// Bytes of line break (any run of CR / LF) at the end of `tail`, the last bytes of a line.
/// `odd`: the whole UTF-16 line has an odd length, so its units cannot be found from the end.
fn line_break_len(tail: &[u8], enc: Enc, odd: bool) -> u64 {
    match enc {
        Enc::Utf8 => tail.iter().rev().take_while(|b| matches!(b, b'\n' | b'\r')).count() as u64,
        Enc::Utf16Le | Enc::Utf16Be if !odd => {
            let le = enc == Enc::Utf16Le;
            let k = tail.len() & !1;
            let units = tail[tail.len() - k..].chunks_exact(2).rev();
            2 * units.take_while(|c| {
                let u = if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) };
                u == 0x0A || u == 0x0D
            }).count() as u64
        }
        _ => 0,
    }
}

fn write_lines(f: &mut File, sig: &FileSig, enc: Enc, rows: &Rows, dest: File, cancel: &AtomicBool) -> std::io::Result<usize> {
    use std::io::Write;
    let mut out = std::io::BufWriter::new(dest);
    let mut buf = vec![0u8; EXPORT_CHUNK];
    let mut n = 0;
    let mut batch = Vec::new().into_iter();
    while n < rows.len() {
        let Some((s, e)) = batch.next() else {
            if cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::other(t("Đã huỷ")));
            }
            let b = rows.batch(n, sig, f)?;
            if b.is_empty() {
                break;
            }
            batch = b.into_iter();
            continue;
        };
        n += 1;
        let e = e.max(s);
        // The line break at the end is left out (a "\n" is written instead).
        let tail_len = (e - s).min(64);
        let tail = read_at(f, e - tail_len, tail_len)?;
        let end = e - line_break_len(&tail, enc, (e - s) % 2 == 1);
        // The line goes through in pieces: one minified line of a few GB must not have to fit
        // in memory.
        f.seek(SeekFrom::Start(s))?;
        let mut left = end - s;
        let mut high: Option<u16> = None;
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::other(t("Đã huỷ")));
            }
            let want = (left.min(EXPORT_CHUNK as u64)) as usize;
            f.read_exact(&mut buf[..want])?;
            left -= want as u64;
            match enc {
                Enc::Utf8 => out.write_all(&buf[..want])?,
                Enc::Utf16Le | Enc::Utf16Be => {
                    let le = enc == Enc::Utf16Le;
                    let mut units: Vec<u16> = high.take().into_iter().collect();
                    units.extend(buf[..want].chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }));
                    // A surrogate pair split by the piece boundary waits for its second half.
                    if left > 0 && units.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
                        high = units.pop();
                    }
                    out.write_all(String::from_utf16_lossy(&units).as_bytes())?;
                    if want % 2 == 1 {
                        out.write_all("\u{FFFD}".as_bytes())?;
                    }
                }
            }
        }
        out.write_all(b"\n")?;
    }
    out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(n)
}

/// Lines closer than `COPY_GAP` are read for a copy in one go, at most `COPY_BLOCK` bytes.
const COPY_BLOCK: u64 = 1 << 20;
const COPY_GAP: u64 = 64 << 10;

/// The text of the lines at `ranges` (ascending), how many, and whether some of it was left out
/// (`MAX_COPY_BYTES`, or a line longer than `MAX_LINE_READ`).
fn copy_ranges(f: &mut File, enc: Enc, ranges: &[(u64, u64)]) -> std::io::Result<(String, usize, bool)> {
    let (mut text, mut n, mut cut) = (String::new(), 0, false);
    let mut i = 0;
    while i < ranges.len() {
        let s = ranges[i].0;
        let mut j = i + 1;
        while j < ranges.len() && ranges[j].1 - s <= COPY_BLOCK && ranges[j].0 - ranges[j - 1].1 <= COPY_GAP {
            j += 1;
        }
        let block = if j > i + 1 { read_full(f, s, ranges[j - 1].1 - s)? } else { Vec::new() };
        for &(a, b) in &ranges[i..j] {
            let (line, line_cut) = if block.is_empty() {
                read_range(f, enc, (a, b))?
            } else {
                let len = (b - a).min(MAX_LINE_READ);
                (decode(&block[(a - s) as usize..(a - s + len) as usize], enc), b - a > len)
            };
            // A line longer than `MAX_LINE_READ` is copied in part: say so.
            cut |= line_cut;
            if n > 0 && text.len() + line.len() + 1 > MAX_COPY_BYTES {
                return Ok((text, n, true));
            }
            if n > 0 {
                text.push('\n');
            }
            text.push_str(&line);
            n += 1;
        }
        i = j;
    }
    Ok((text, n, cut))
}

/// The lines of a copy, found but not read yet.
struct CopyJob {
    path: PathBuf,
    sig: FileSig,
    enc: Enc,
    ranges: Vec<(u64, u64)>,
    /// Not all the selected lines (`MAX_COPY_LINES`).
    cut: bool,
}

type Copied = std::io::Result<(String, usize, bool)>;

impl CopyJob {
    /// Few enough bytes, close together, to be read at once in the frame of the key press.
    fn small(&self) -> bool {
        self.ranges.first().zip(self.ranges.last()).is_none_or(|(a, b)| b.1 - a.0 <= COPY_GAP)
    }

    fn run(&self) -> Copied {
        let mut f = File::open(&self.path)?;
        self.sig.check(&mut f)?;
        let (text, n, cut) = copy_ranges(&mut f, self.enc, &self.ranges)?;
        Ok((text, n, cut || self.cut))
    }
}

/// Puts the copied lines on the clipboard and says so.
fn finish_copy(ctx: &egui::Context, r: Copied) {
    match r {
        Ok((text, n, cut)) => {
            ctx.copy_text(text);
            let msg = if cut { tf(format!("Đã sao chép {} dòng (giới hạn)", fmt_count(n as u64))) } else { tf(format!("Đã sao chép {} dòng", fmt_count(n as u64))) };
            kit::toast(ctx, kit::Kind::Ok, msg);
        }
        Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được file: {e}"))),
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-logview.json")
}

/// Reads the settings; a file that cannot be read or parsed is kept (`blocked`), never replaced by
/// defaults: it holds the bookmarks, the rules and the history.
fn load_saved(path: &Path) -> crate::theme::Kept<Saved> {
    crate::theme::load_or_keep(path, !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none())
}

/// Writes the settings, unless the file there could not be read (`blocked`). Tells whether it did.
fn write_saved(path: &Path, blocked: bool, s: &Saved) -> bool {
    !blocked && serde_json::to_string_pretty(s).is_ok_and(|t| crate::theme::write_atomic(path, &t).is_ok())
}

/// Puts `path` first in the recent list (no duplicates, at most `MAX_RECENT`).
fn push_recent(list: &mut Vec<String>, path: &str) {
    list.retain(|p| !p.eq_ignore_ascii_case(path));
    list.insert(0, path.to_string());
    list.truncate(MAX_RECENT);
}

fn fmt_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < U.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[u]) }
}

/// 1234567 → "1,234,567".
fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The sideways scroll that shows `x0..x1` in a view `w` wide: unchanged when it is in view, the
/// start of the line when that shows it, else with some text before it.
fn scroll_to_span(cur: f32, w: f32, x0: f32, x1: f32) -> f32 {
    if x0 >= cur && x1 <= cur + w {
        cur
    } else if x1 <= w {
        0.0
    } else {
        (x0 - w * 0.3).max(0.0)
    }
}

/// The match to go to from line `cur` (else from the line `top` at the top of the view, itself
/// included), and whether it was found by starting over at the other end of the file.
fn step_hit(all: &[u64], cur: Option<u64>, top: u64, fwd: bool) -> Option<(u64, bool)> {
    if fwd {
        let i = cur.map_or_else(|| all.partition_point(|&l| l < top), |c| all.partition_point(|&l| l <= c));
        all.get(i).map(|l| (*l, false)).or(all.first().map(|l| (*l, true)))
    } else {
        let i = all.partition_point(|&l| l < cur.unwrap_or(top));
        i.checked_sub(1).and_then(|i| all.get(i)).map(|l| (*l, false)).or(all.last().map(|l| (*l, true)))
    }
}

/// The part of a line that is drawn (a tab as four spaces, so the indent of a stack trace shows),
/// and how many chars before it are left out. Of a very long line that is its start, or the text
/// around the first match when the match lies past that: it could not be seen at all.
fn shown_text(raw: &str, cut: bool, re: Option<&Regex>) -> (String, usize) {
    let long = raw.char_indices().nth(MAX_SHOW_CHARS).map(|c| c.0);
    let skip = match (long, re) {
        (Some(end), Some(re)) => re.find(raw).filter(|m| m.end() > m.start() && m.end() > end).map_or(0, |m| raw[..m.start()].chars().count().saturating_sub(200)),
        _ => 0,
    };
    let mut out = String::with_capacity(raw.len().min(MAX_SHOW_CHARS) + 8);
    if skip > 0 {
        out.push_str("… ");
    }
    let mut it = raw.chars().skip(skip);
    for c in it.by_ref().take(MAX_SHOW_CHARS) {
        if c == '\t' { out.push_str("    ") } else { out.push(c) }
    }
    if cut || it.next().is_some() {
        out.push_str(" …");
    }
    (out, skip)
}

/// The char of the line at char `at` of its `shown_text` (the nearer side of a tab).
fn shown_to_raw(raw: &str, skip: usize, at: usize) -> usize {
    let mut pos = if skip > 0 { 2 } else { 0 };
    let mut i = skip;
    for c in raw.chars().skip(skip).take(MAX_SHOW_CHARS) {
        let w = if c == '\t' { 4 } else { 1 };
        // At or before the middle of this char: its start.
        if at <= pos || at - pos <= w / 2 {
            break;
        }
        pos += w;
        i += 1;
    }
    i
}

/// The other way round: where char `at` of the line is in its `shown_text`.
fn raw_to_shown(raw: &str, skip: usize, at: usize) -> usize {
    let lead = if skip > 0 { 2 } else { 0 };
    lead + raw.chars().skip(skip).take(at.saturating_sub(skip).min(MAX_SHOW_CHARS)).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>()
}

/// Chars `a..b` of a line.
fn char_slice(raw: &str, a: usize, b: usize) -> String {
    raw.chars().skip(a).take(b.saturating_sub(a)).collect()
}

/// The word at char `at`, as a double click takes it: letters, digits and `_`, with `-` and `.`
/// inside, so an id, an IP address or a class name comes whole.
fn word_span(raw: &str, at: usize) -> Option<(usize, usize)> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let edge = |c: char| matches!(c, '-' | '.');
    // A click on the right half of the last letter gives the place after it.
    let from = at.saturating_sub(4096);
    let v: Vec<char> = raw.chars().skip(from).take(8192).collect();
    let k = at - from;
    let k = if v.get(k).is_some_and(|c| word(*c)) { k } else { k.checked_sub(1).filter(|k| v.get(*k).is_some_and(|c| word(*c)))? };
    let mut a = k - v[..k].iter().rev().take_while(|c| word(**c)).count();
    let mut b = k + v[k..].iter().take_while(|c| word(**c)).count();
    while a < b && edge(v[a]) {
        a += 1;
    }
    while b > a && edge(v[b - 1]) {
        b -= 1;
    }
    (a < b).then_some((from + a, from + b))
}

/// Adds `text` to the texts left out. The box holds one pattern: a second text makes it a regex
/// (`a|b`), and the search text, which shares the switch, is escaped to keep its meaning.
fn add_exclude(spec: &mut FilterSpec, text: &str) {
    if spec.exclude.is_empty() {
        spec.exclude = if spec.regex { regex::escape(text) } else { text.to_string() };
        return;
    }
    if !spec.regex {
        spec.regex = true;
        spec.query = regex::escape(&spec.query);
        spec.exclude = regex::escape(&spec.exclude);
    }
    spec.exclude = format!("{}|{}", spec.exclude, regex::escape(text));
}

/// What the line menu does with the selected text.
#[derive(Clone, Copy)]
enum TextAct {
    Filter,
    Exclude,
    Color,
}

/// The colours new highlight rules take in turn.
const RULE_COLORS: [[u8; 3]; 5] = [[0xd9, 0x8e, 0x1c], [0x3b, 0x8e, 0xd8], [0x5f, 0xb7, 0x60], [0x89, 0x57, 0xe5], [0xe5, 0x53, 0x4b]];

/// The length of a scroll bar's handle that stands for `share` of its track: at least 24 px, but
/// never more than the track (`clamp` panics when its limits are the wrong way round).
fn thumb_len(track: f32, share: f32) -> f32 {
    let track = track.max(0.0);
    (track * share).clamp(24.0_f32.min(track), track)
}

/// Lines added since `base` (none while it is not known, or after the file shrank).
fn new_lines(base: Option<u64>, now: u64) -> u64 {
    base.map_or(0, |b| now.saturating_sub(b))
}

/// Opens the file's folder with the file selected (Explorer `/select,"path"`).
fn reveal_file(ctx: &egui::Context, path: &Path) {
    #[cfg(windows)]
    let r = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display().to_string().replace('"', ""))).spawn()
    };
    #[cfg(not(windows))]
    let r = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    if let Err(e) = r {
        kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được thư mục: {e}")));
    }
}

/// The time range bound a line gives: its own stamp, as the filter box takes it.
fn line_bound(text: &str) -> Option<String> {
    parse_ts(text).map(fmt_ts)
}

/// A typed line number ("1,234" or " 1234 ") as a 0-based line.
fn parse_line_no(s: &str) -> Option<u64> {
    let d: String = s.chars().filter(|c| !matches!(c, ',' | '.' | ' ' | '_')).collect();
    d.parse::<u64>().ok().filter(|n| *n > 0).map(|n| n - 1)
}

// ---------------------------------------------------------------------------------------------
// The open document

struct Line {
    text: String,
    cut: bool,
    level: Option<Level>,
    pretty: Option<String>,
}

struct Doc {
    path: PathBuf,
    /// The file read: `path`, or what a gzip file was unpacked to.
    read: PathBuf,
    shared: Arc<Shared>,
    file: Option<File>,
    file_gen: u64,
    /// When a line could not be read: until `READ_RETRY` later the disk is left alone (a dead
    /// network drive can take long to answer, and this is the UI thread).
    read_failed: Option<Instant>,
    cache: HashMap<u64, Arc<Line>>,
    job: Option<FilterJob>,
    job_spec: Option<FilterSpec>,
    hl: Option<Regex>,
    /// First row on screen.
    top: u64,
    /// Pixels of that row above the view: only for a row taller than the view (an open JSON, a
    /// long wrapped line), which could not be read to its end by whole rows.
    off: f32,
    /// The line at the top, and whether the cursor line was on screen, in the last frame.
    top_line: u64,
    sel_seen: bool,
    /// A line to put back at the top once the new filter's results reach it.
    anchor: Option<u64>,
    /// Also scroll sideways to the match on the cursor line.
    reveal_x: bool,
    /// A new filter: show the match of the first row if it lies far along a very long line.
    first_x: bool,
    wheel: f32,
    hscroll: f32,
    max_w: f32,
    /// Rows fully on screen in the last frame.
    shown: u64,
    /// Selected lines: (anchor, cursor), file line numbers.
    sel: Option<(u64, u64)>,
    /// Text selected inside the cursor line: (line, from, to) in chars of the line, either order.
    part: Option<(u64, usize, usize)>,
    /// Where a drag began: the line, and the char in it (None: on the line numbers).
    drag: Option<(u64, Option<usize>)>,
    /// A step to the next (true) or previous match asked for before the filter had found one.
    pending: Option<bool>,
    expanded: HashSet<u64>,
    /// Scroll so the cursor line is in view on the next frame.
    reveal: bool,
    /// Bookmarked lines.
    marks: BTreeSet<u64>,
    /// The index generation the bookmarks belong to (0: not seen yet). A later one means the file
    /// was truncated or replaced, and the bookmarks no longer point at the same lines.
    marks_gen: u64,
    /// The level histogram worker, while the histogram is shown.
    hist: Option<HistJob>,
    /// This tab was being followed when another one was shown (the shown tab's is `State::follow`).
    follow: bool,
    /// Lines in the file when the view last followed it (or first finished reading it): the
    /// lines past that are new to the user.
    base_lines: Option<u64>,
}

/// Less than `SHOWN_TICK`: the next frame of an idle page tries again.
const READ_RETRY: Duration = Duration::from_millis(900);

/// Shown for a line that could not be read (it must not pass for an empty one).
fn unread_line() -> Arc<Line> {
    Arc::new(Line { text: t("Không đọc được dòng này").to_string(), cut: false, level: None, pretty: None })
}

impl Drop for Doc {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.wake();
    }
}

impl Doc {
    fn open(path: PathBuf, ctx: &egui::Context, marks: BTreeSet<u64>) -> Doc {
        let shared = Arc::new(Shared::new(true));
        let (p2, s2, c2) = (path.clone(), shared.clone(), ctx.clone());
        // Made here, empty, so that the filter's worker has a file to open meanwhile.
        let unpacked = is_gz(&path).then(Unpacked::new);
        let read = unpacked.as_ref().and_then(|u| u.as_ref().ok()).map_or_else(|| path.clone(), |u| u.path.clone());
        let _ = std::thread::Builder::new().name("logview-index".into()).spawn(move || match unpacked {
            None => index_worker(p2, s2, c2),
            Some(u) => {
                // Kept until the tab is closed and the worker ends.
                let filled = u.map_err(|e| e.to_string()).and_then(|mut u| u.fill(&p2).map(|_| u));
                match filled {
                    Ok(u) => index_worker(u.path.clone(), s2, c2),
                    Err(e) => {
                        let mut w = s2.index.write().unwrap();
                        w.error = Some(e);
                        w.indexing = false;
                        drop(w);
                        c2.request_repaint();
                    }
                }
            }
        });
        Doc {
            path,
            read,
            shared,
            file: None,
            file_gen: 0,
            read_failed: None,
            cache: HashMap::new(),
            job: None,
            job_spec: None,
            hl: None,
            top: 0,
            off: 0.0,
            top_line: 0,
            sel_seen: false,
            anchor: None,
            reveal_x: false,
            first_x: false,
            wheel: 0.0,
            hscroll: 0.0,
            max_w: 0.0,
            shown: 1,
            sel: None,
            part: None,
            drag: None,
            pending: None,
            expanded: HashSet::new(),
            reveal: false,
            marks,
            marks_gen: 0,
            hist: None,
            follow: false,
            base_lines: None,
        }
    }

    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Drops the bookmarks when the file was replaced since they were set. True when it did.
    fn check_marks(&mut self) -> bool {
        let g = self.shared.index.read().unwrap().generation;
        if g == 0 {
            return false;
        }
        if self.marks_gen == 0 {
            self.marks_gen = g;
            return false;
        }
        if g != self.marks_gen {
            self.marks_gen = g;
            if !self.marks.is_empty() {
                self.marks.clear();
                return true;
            }
        }
        false
    }

    /// The text selected inside the cursor line, in order (a cursor moved elsewhere drops it).
    fn part(&self) -> Option<(u64, usize, usize)> {
        self.part.filter(|(l, a, b)| a != b && self.sel == Some((*l, *l))).map(|(l, a, b)| (l, a.min(b), a.max(b)))
    }

    /// The whole file is indexed and filtered: `shown_rows` misses nothing.
    fn settled(&self) -> bool {
        let ix = self.shared.index.read().unwrap();
        // Bytes the index worker could not read (yet) are missing lines too.
        !ix.indexing && ix.error.is_none() && ix.scanned >= ix.len && self.job.as_ref().is_none_or(|j| {
            let o = j.out.lock().unwrap();
            o.caught_up && o.generation == ix.generation
        })
    }

    /// The lines shown now, the filter's or every one, and what the file they are in looks like.
    fn shown_rows(&self) -> (Enc, FileSig, Rows) {
        let ix = self.shared.index.read().unwrap();
        let rows = match &self.job {
            Some(j) => {
                let o = j.out.lock().unwrap();
                Rows::Ranges(o.matches.iter().copied().chain(o.tail).filter_map(|l| ix.range(l)).collect())
            }
            None => Rows::All { sh: self.shared.clone(), generation: ix.generation, lines: ix.lines(), end: ix.scanned },
        };
        (ix.enc, ix.sig.clone(), rows)
    }

    /// Line `i` as shown (cached; the last line is re-read while it may still grow).
    fn line(&mut self, ix: &Index, i: u64) -> Arc<Line> {
        if self.file_gen != ix.generation {
            self.file = None;
            self.read_failed = None;
            self.cache.clear();
            // Another file under the same name (0: this one was only opened).
            if self.file_gen != 0 {
                self.expanded.clear();
                self.part = None;
            }
            self.file_gen = ix.generation;
            self.max_w = 0.0;
        }
        if let Some(l) = self.cache.get(&i) {
            return l.clone();
        }
        let Some(r) = ix.range(i) else { return Arc::new(Line { text: String::new(), cut: false, level: None, pretty: None }) };
        if self.read_failed.is_some_and(|t| t.elapsed() < READ_RETRY) {
            return unread_line();
        }
        let mut read = self.file.as_mut().and_then(|f| read_range(f, ix.enc, r).ok());
        if read.is_none() {
            // The handle may be dead although the file is fine (a network drive that reconnected).
            self.file = File::open(&self.read).ok();
            read = self.file.as_mut().and_then(|f| read_range(f, ix.enc, r).ok());
        }
        let Some((text, cut)) = read else {
            self.file = None;
            self.read_failed = Some(Instant::now());
            return unread_line();
        };
        self.read_failed = None;
        let (level, pretty) = analyze(&text);
        let line = Arc::new(Line { text, cut, level, pretty });
        if i < ix.complete() {
            if self.cache.len() > 4000 {
                self.cache.clear();
            }
            self.cache.insert(i, line.clone());
        }
        line
    }

    /// The stamp of line `l`, or of the nearest stamped line above it, looking at most 20 lines up
    /// and not above `floor`.
    fn stamp_near(&mut self, ix: &Index, l: u64, floor: u64) -> Option<Ts> {
        let lo = l.saturating_sub(20).max(floor);
        (lo..=l).rev().find_map(|i| parse_ts(&self.line(ix, i).text))
    }

    /// The stamp of the last lines of the file.
    fn last_stamp(&mut self) -> Option<Ts> {
        let shared = self.shared.clone();
        let ix = shared.index.read().unwrap();
        self.stamp_near(&ix, ix.lines().checked_sub(1)?, 0)
    }

    /// The rows are about to change (another filter or mode): stay at the cursor line when it is
    /// on screen, else at the line at the top.
    fn keep_place(&mut self) {
        self.max_w = 0.0;
        if self.reveal || self.anchor.is_some() {
            return;
        }
        if self.sel.is_some() && self.sel_seen {
            self.reveal = true;
        } else {
            self.anchor = Some(self.top_line);
        }
    }

    /// Restarts the filter worker when the filter changed. Gives the regex error, if any.
    fn sync_filter(&mut self, spec: &FilterSpec, ctx: &egui::Context) -> Option<String> {
        if self.job_spec.as_ref() == Some(spec) {
            return None;
        }
        self.job_spec = Some(spec.clone());
        self.job = None;
        self.hl = None;
        self.pending = None;
        self.keep_place();
        if !spec.active() {
            return None;
        }
        match Matcher::new(spec) {
            Err(e) => Some(e),
            Ok(m) => {
                self.hl = m.re.clone();
                self.first_x = self.hl.is_some();
                let cancel = Arc::new(AtomicBool::new(false));
                let out = Arc::new(Mutex::new(FilterOut { generation: u64::MAX, ..Default::default() }));
                let (p2, s2, c2, o2, x2) = (self.read.clone(), self.shared.clone(), cancel.clone(), out.clone(), ctx.clone());
                let thread = std::thread::Builder::new().name("logview-filter".into()).spawn(move || filter_worker(p2, s2, m, c2, o2, x2)).ok().map(|h| h.thread().clone());
                self.job = Some(FilterJob { cancel, out, thread });
                None
            }
        }
    }

    /// The selected lines (only the shown ones when filtering), to be read by `CopyJob::run`.
    fn selected(&self, only: bool) -> Option<CopyJob> {
        let (a, b) = self.sel?;
        let (a, b) = (a.min(b), a.max(b));
        let ix = self.shared.index.read().unwrap();
        let lines: Vec<u64> = match (&self.job, only) {
            (Some(j), true) => {
                let o = j.out.lock().unwrap();
                let s = o.matches.partition_point(|&l| l < a);
                let mut v: Vec<u64> = o.matches[s..].iter().copied().take_while(|&l| l <= b).take(MAX_COPY_LINES).collect();
                if let Some(t) = o.tail.filter(|t| (a..=b).contains(t)) {
                    v.push(t);
                }
                v
            }
            _ => (a..=b.min(ix.lines().saturating_sub(1))).take(MAX_COPY_LINES).collect(),
        };
        let ranges: Vec<(u64, u64)> = lines.iter().filter_map(|&i| ix.range(i)).collect();
        // None: the selection lies past the end (the file shrank).
        (!ranges.is_empty()).then(|| CopyJob { path: self.read.clone(), sig: ix.sig.clone(), enc: ix.enc, ranges, cut: lines.len() >= MAX_COPY_LINES })
    }
}

// ---------------------------------------------------------------------------------------------
// The page

pub struct State {
    /// The open files (tabs) and the one shown.
    docs: Vec<Doc>,
    cur: usize,
    recent: Vec<String>,
    wrap: bool,
    follow: bool,
    /// Highlight matches instead of showing only them.
    highlight: bool,
    spec: FilterSpec,
    filter_err: Option<String>,
    goto: String,
    rules: Vec<HlRule>,
    /// The enabled rules, compiled, and each rule's error.
    rules_re: Vec<(Regex, Color32)>,
    rules_err: Vec<Option<String>>,
    rules_open: bool,
    rules_dirty: bool,
    marks: Vec<(String, Vec<u64>)>,
    /// An export running in the background.
    exporting: Option<Arc<AtomicBool>>,
    /// A copy of many lines being read, and its text once done.
    copying: Option<Arc<Mutex<Option<Copied>>>>,
    /// The time range as typed, and whether each part is not a time.
    time_from: String,
    time_to: String,
    time_bad: (bool, bool),
    hist_open: bool,
    /// On a very narrow page: the whole filter bar is shown, not only the search box.
    more: bool,
    /// The bookmarks menu's "clear all" was clicked once and waits for the second click.
    marks_clear_armed: bool,
    /// The filter history.
    queries: Vec<SavedQuery>,
    /// Test switch DEVSUITE_NATIVE_LOGVIEW_OPEN: files (parted by "|") opened on the first frame,
    /// so a screenshot run can show a log.
    open_env: Option<String>,
    /// Test switch DEVSUITE_NATIVE_LOGVIEW_SET (screenshot runs only), see `preset`.
    set_env: Option<String>,
    /// Scroll the tab strip to the current tab.
    tab_reveal: bool,
    /// The settings file could not be read or parsed: it is not written in this run.
    blocked: bool,
    /// What went wrong reading it, shown once.
    load_problem: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        // Unpacked logs hold what the originals do: none is left lying about after a crash.
        sweep_unpacked();
        let kept = load_saved(&saved_path());
        let s = kept.value;
        let (rules_re, rules_err) = compile_rules(&s.rules);
        State {
            docs: Vec::new(),
            cur: 0,
            recent: s.recent,
            wrap: s.wrap,
            follow: false,
            highlight: s.highlight,
            spec: FilterSpec { context: if CONTEXT_STEPS.contains(&s.context) { s.context } else { 0 }, ..Default::default() },
            filter_err: None,
            goto: String::new(),
            rules: s.rules,
            rules_re,
            rules_err,
            rules_open: false,
            rules_dirty: false,
            marks: s.marks,
            exporting: None,
            copying: None,
            time_from: String::new(),
            time_to: String::new(),
            time_bad: (false, false),
            hist_open: s.hist,
            more: false,
            marks_clear_armed: false,
            queries: s.queries,
            open_env: std::env::var("DEVSUITE_NATIVE_LOGVIEW_OPEN").ok(),
            set_env: std::env::var_os("DEVSUITE_NATIVE_SHOT").and_then(|_| std::env::var("DEVSUITE_NATIVE_LOGVIEW_SET").ok()),
            tab_reveal: false,
            blocked: kept.blocked,
            load_problem: kept.problem,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if self.rules_dirty {
            self.save();
        }
        if let Some(c) = &self.exporting {
            c.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Only,
    Highlight,
}

fn filter_id() -> egui::Id {
    egui::Id::NULL.with("tb-logview-filter")
}

fn goto_id() -> egui::Id {
    egui::Id::NULL.with("tb-logview-goto")
}

fn view_id() -> egui::Id {
    egui::Id::NULL.with("tb-logview-view")
}

/// A 30 px toggle chip, accent when on; `dot` puts a coloured dot before the label.
fn chip(ui: &mut egui::Ui, p: &Palette, label: &str, on: bool, dot: Option<Color32>, tip: &str) -> egui::Response {
    let font = FontId::proportional(12.5);
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x);
    let dw = if dot.is_some() { 12.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw + dw + 20.0, 30.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = if on { kit::accent_bg(p) } else { kit::mix(p.bg2, p.bg3, h) };
    let stroke = if on { p.accent } else { kit::mix(crate::theme::border2(p), p.accent, h * 0.7) };
    ui.painter().rect(rect, 7.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let mut x = rect.left() + 10.0;
    if let Some(c) = dot {
        ui.painter().circle_filled(egui::pos2(x + 4.0, rect.center().y), 4.0, if on { c } else { c.gamma_multiply(0.45) });
        x += dw;
    }
    // Not the faint grey of a disabled button: an off chip can be clicked.
    let fg = if on { p.fg } else { kit::mix(p.fg2, p.fg, h) };
    ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
    kit::focus_ring(ui, p, &resp, rect, 7.0);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Whether a toolbar group `known` wide (None: not measured yet) goes on the row with `left` px
/// free, after a separator taking `sep` px.
fn group_fits(known: Option<f32>, left: f32, sep: f32) -> bool {
    known.is_some_and(|w| w + sep <= left)
}

/// A group of widgets of a wrapping toolbar row: it starts a new row when it does not fit whole, and
/// the separator is drawn only between two groups on the same row. Its width is measured as it is
/// drawn; a frame where it changed is laid out again at once.
fn group(ui: &mut egui::Ui, p: &Palette, key: &str, first: bool, add: impl FnOnce(&mut egui::Ui)) {
    let id = egui::Id::NULL.with(("tb-logview-group", key));
    let known = ui.data(|d| d.get_temp::<f32>(id));
    let gap = ui.spacing().item_spacing.x;
    if !first {
        if group_fits(known, ui.available_size_before_wrap().x, 13.0 + gap) {
            kit::tb_sep(ui, p);
        } else {
            ui.end_row();
        }
    }
    let start = ui.cursor().min;
    add(ui);
    let end = ui.cursor().min;
    // Wider than a whole row (it wrapped inside): always on its own rows.
    let w = if (end.y - start.y).abs() < 1.0 { end.x - gap - start.x } else { f32::MAX };
    if known.is_none_or(|k| (k - w).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, w));
        ui.ctx().request_discard("logview: a toolbar group changed width");
        ui.ctx().request_repaint();
    }
}

/// A button that can be disabled, in a wrapping row. `add_enabled_ui` makes a child that does not
/// wrap: at the end of a row it ran past the right edge and stacked its buttons.
fn row_btn(ui: &mut egui::Ui, p: &Palette, on: bool, icon: &str, label: &str, width: f32) -> egui::Response {
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label))
}

/// Below this width the toolbar shows icons without labels and the boxes get narrower.
const NARROW: f32 = 860.0;
/// Below this one (split view) the filter bar is one row, with a button that shows the rest: on
/// nine rows of controls the log had five lines.
const TINY: f32 = 480.0;

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if let Some(m) = self.load_problem.take() {
            kit::toast(&ctx, kit::Kind::Error, m);
            kit::toast(&ctx, kit::Kind::Info, t("Dấu trang, quy tắc và lịch sử lọc của trang log sẽ không được lưu trong lần chạy này"));
        }
        if let Some(files) = self.open_env.take() {
            for f in files.split('|').filter(|f| !f.is_empty()) {
                self.open(PathBuf::from(f), &ctx);
            }
            if let Some(set) = self.set_env.take() {
                self.preset(&set);
            }
        }
        // Files dropped on the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        // Several dropped files open as several tabs.
        for path in dropped.into_iter().take(MAX_TABS) {
            self.open(path, &ctx);
        }
        if self.exporting.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            self.exporting = None;
        }
        if let Some(r) = self.copying.as_ref().and_then(|c| c.lock().unwrap().take()) {
            self.copying = None;
            finish_copy(&ctx, r);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::O)) {
            self.pick(&ctx);
        }
        if !self.docs.is_empty() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
                ctx.memory_mut(|m| m.request_focus(filter_id()));
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::G)) {
                self.more = true;
                ctx.memory_mut(|m| m.request_focus(goto_id()));
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::W)) {
                self.close_tab(self.cur);
            }
            let n = self.docs.len();
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Tab) || i.consume_key(egui::Modifiers::COMMAND, Key::PageUp)) {
                self.switch_tab((self.cur + n - 1) % n);
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Tab) || i.consume_key(egui::Modifiers::COMMAND, Key::PageDown)) {
                self.switch_tab((self.cur + 1) % n);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F2)) {
                self.toggle_mark(&ctx);
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, Key::F2)) {
                self.jump_mark(false, &ctx);
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F2)) {
                self.jump_mark(true, &ctx);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::S)) {
                self.export(&ctx);
            }
        }
        // The workers poll a file only while the page shows it (or follows it): the tabs in the
        // background park too, and are woken when their tab is picked.
        for (i, d) in self.docs.iter().enumerate() {
            if i == self.cur {
                d.shared.mark_seen();
                if !ctx.input(|i| i.viewport().minimized == Some(true)) {
                    ctx.request_repaint_after(SHOWN_TICK);
                }
            }
            d.shared.follow.store(self.follow && i == self.cur, Ordering::Relaxed);
        }
        // The time range, parsed as typed.
        let (from, to) = (parse_bound(&self.time_from, false), parse_bound(&self.time_to, true));
        self.time_bad = (from.is_err(), to.is_err());
        self.spec.from = from.unwrap_or(None);
        self.spec.to = to.unwrap_or(None);
        if self.docs.get_mut(self.cur).is_some_and(|d| d.check_marks()) {
            kit::toast(&ctx, kit::Kind::Info, t("File đã bị thay thế: các dấu trang đã được xoá"));
            self.save_marks();
        }
        let full = ui.max_rect();
        // The strips touch: the page colour showed through the gaps between them.
        let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        self.toolbar(ui, p);
        if self.docs.len() > 1 {
            self.tab_bar(ui, p);
        }
        if !self.docs.is_empty() {
            self.filter_bar(ui, p);
            if self.hist_open {
                self.hist_panel(ui, p);
            }
        }
        if !self.hist_open {
            for d in &mut self.docs {
                d.hist = None;
            }
        }
        let (line, _) = ui.allocate_exact_size(Vec2::new(full.width(), 1.0), Sense::hover());
        ui.painter().hline(full.x_range(), line.center().y, Stroke::new(1.0, p.border));
        ui.spacing_mut().item_spacing.y = gap;
        if let Some(doc) = self.docs.get_mut(self.cur) {
            if let Some(e) = doc.sync_filter(&self.spec, &ctx) {
                self.filter_err = Some(e);
            } else if doc.job_spec.as_ref() == Some(&self.spec) && (doc.job.is_some() || !self.spec.active()) {
                self.filter_err = None;
            }
        }
        // A step asked for while the filter was still looking (only looked at once it may be there:
        // the list of matches is long).
        let step = self.docs.get(self.cur).and_then(|d| {
            let (fwd, j) = (d.pending?, d.job.as_ref()?);
            let o = j.out.lock().unwrap();
            let from = d.sel.map_or(d.top_line, |s| s.1);
            (o.caught_up || (fwd && o.hit_lines().last().is_some_and(|l| *l > from))).then_some(fwd)
        });
        if let Some(fwd) = step {
            self.next_match(fwd, &ctx);
        }
        self.rules_window(&ctx, p);
        if self.docs.is_empty() {
            self.empty(ui, p);
        } else {
            let status_h = 22.0;
            let body = egui::Rect::from_min_max(ui.cursor().min, egui::pos2(ui.max_rect().right(), ui.max_rect().bottom() - status_h));
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| self.view(ui, p));
            let status = egui::Rect::from_min_max(egui::pos2(body.left(), body.bottom()), ui.max_rect().right_bottom());
            ui.scope_builder(egui::UiBuilder::new().max_rect(status), |ui| {
                // The bar is lower than a row of controls: at their height its text was cut off.
                ui.spacing_mut().interact_size.y = 16.0;
                self.status(ui, p);
            });
            ui.painter().hline(status.x_range(), status.top() + 0.5, Stroke::new(1.0, p.border));
            ui.advance_cursor_after_rect(egui::Rect::from_min_max(body.min, ui.max_rect().right_bottom()));
        }
        // A file hovering over the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = full.shrink(10.0);
            ui.painter().rect(r, 10.0, kit::accent_bg(p), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t("Thả file log vào đây để mở"), FontId::proportional(15.0), p.fg);
        }
    }

    /// Puts the page in a state a screenshot cannot click its way to: parts split by "&&", each
    /// q=… ex=… from=… to=… levels=EWIDT sel=5 or 5-9 part=5:24-30 (line, chars) json=5, or
    /// regex, case, follow, rules, more.
    fn preset(&mut self, set: &str) {
        let nums = |v: &str| v.split([':', '-']).filter_map(|n| n.parse::<u64>().ok()).collect::<Vec<_>>();
        for part in set.split("&&") {
            let (k, v) = part.split_once('=').unwrap_or((part, ""));
            match k {
                "q" => self.spec.query = v.into(),
                "ex" => self.spec.exclude = v.into(),
                "from" => self.time_from = v.into(),
                "to" => self.time_to = v.into(),
                "levels" => self.spec.levels = std::array::from_fn(|i| v.contains(&LEVELS[i].name()[..1])),
                "regex" => self.spec.regex = true,
                "case" => self.spec.case = true,
                "follow" => self.follow = true,
                "rules" => self.rules_open = true,
                "more" => self.more = true,
                _ => {
                    let Some(d) = self.docs.get_mut(self.cur) else { continue };
                    match (k, nums(v).as_slice()) {
                        ("sel", [a, rest @ ..]) => d.sel = Some((a - 1, rest.first().unwrap_or(a) - 1)),
                        ("json", [l]) => {
                            d.expanded.insert(l - 1);
                        }
                        ("part", [l, a, b]) => {
                            d.sel = Some((l - 1, l - 1));
                            d.part = Some((l - 1, *a as usize, *b as usize));
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Puts the filter in use first in the history, unless one of its regexes is wrong.
    fn keep_query(&mut self) {
        let s = SavedQuery::of(&self.spec);
        if s.q.trim().is_empty() || self.queries.first() == Some(&s) || [&s.q, s.exclude.as_ref().unwrap_or(&s.q)].iter().any(|x| spec_pattern(&self.spec, x).is_err()) {
            return;
        }
        push_query(&mut self.queries, s);
        self.save();
    }

    /// Does `act` with a text taken from a line.
    fn text_act(&mut self, act: TextAct, text: &str, ctx: &egui::Context) {
        match act {
            TextAct::Filter => {
                self.spec.query = if self.spec.regex { regex::escape(text) } else { text.to_string() };
                self.keep_query();
            }
            TextAct::Exclude => add_exclude(&mut self.spec, text),
            TextAct::Color => {
                let pattern = regex::escape(text);
                if let Some(r) = self.rules.iter_mut().find(|r| r.pattern == pattern) {
                    r.on = true;
                } else if self.rules.len() >= MAX_RULES {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Tối đa {MAX_RULES} quy tắc tô màu")));
                    return;
                } else {
                    self.rules.push(HlRule { pattern, color: RULE_COLORS[self.rules.len() % RULE_COLORS.len()], on: true });
                }
                (self.rules_re, self.rules_err) = compile_rules(&self.rules);
                self.save();
            }
        }
    }

    fn save(&self) {
        // A screenshot run never writes the user's settings.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let s = Saved { recent: self.recent.clone(), wrap: self.wrap, highlight: self.highlight, rules: self.rules.clone(), marks: self.marks.clone(), hist: self.hist_open, context: self.spec.context, queries: self.queries.clone() };
        write_saved(&saved_path(), self.blocked, &s);
    }

    /// Keeps the bookmarks of the current tab in the settings.
    fn save_marks(&mut self) {
        let Some(d) = self.docs.get(self.cur) else { return };
        store_marks(&mut self.marks, &d.path.to_string_lossy(), &d.marks);
        self.save();
    }

    fn close_tab(&mut self, i: usize) {
        if i < self.docs.len() {
            let shown = i == self.cur;
            self.docs.remove(i);
            if self.cur > i || self.cur >= self.docs.len() {
                self.cur = self.cur.saturating_sub(1);
            }
            // Closing another tab leaves the one shown as it is.
            if shown {
                self.follow = self.docs.get(self.cur).is_some_and(|d| d.follow);
                self.goto.clear();
            }
            self.tab_reveal = true;
        }
    }

    fn switch_tab(&mut self, i: usize) {
        if i < self.docs.len() && i != self.cur {
            // Each tab keeps following (or not) while another one is looked at.
            if let Some(d) = self.docs.get_mut(self.cur) {
                d.follow = self.follow;
            }
            self.cur = i;
            self.follow = self.docs[i].follow;
            self.goto.clear();
            self.tab_reveal = true;
        }
    }

    /// Toggles the bookmark on the cursor line of the current tab.
    fn toggle_mark(&mut self, ctx: &egui::Context) {
        let Some(d) = self.docs.get_mut(self.cur) else { return };
        let Some((_, c)) = d.sel else {
            kit::toast(ctx, kit::Kind::Info, t("Chọn một dòng trước"));
            return;
        };
        if !d.marks.remove(&c) {
            if d.marks.len() >= MAX_MARKS {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Tối đa {MAX_MARKS} dấu trang mỗi file")));
                return;
            }
            d.marks.insert(c);
        }
        self.save_marks();
    }

    /// Moves the cursor to the next (or previous) bookmark.
    fn jump_mark(&mut self, fwd: bool, ctx: &egui::Context) {
        let Some(d) = self.docs.get_mut(self.cur) else { return };
        match step_mark(&d.marks, d.sel.map(|s| s.1), fwd) {
            Some(l) => {
                d.sel = Some((l, l));
                d.reveal = true;
                self.follow = false;
            }
            None => kit::toast(ctx, kit::Kind::Info, t("Chưa có dấu trang nào (Ctrl+F2 để đánh dấu dòng)")),
        }
    }

    /// Asks where to save, then writes the shown lines there in the background.
    fn export(&mut self, ctx: &egui::Context) {
        let Some(d) = self.docs.get(self.cur) else { return };
        if self.exporting.is_some() {
            return;
        }
        // The lines not found yet would be missing from the new file, without a word.
        if !d.settled() {
            let gone = d.shared.index.read().unwrap().error.clone();
            if let Some(e) = gone.or_else(|| d.job.as_ref().and_then(|j| j.out.lock().unwrap().error.clone())) {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được file: {e}")));
                return;
            }
            kit::toast(ctx, kit::Kind::Info, t("Đang đọc hoặc lọc file: chờ xong rồi xuất để không thiếu dòng"));
            return;
        }
        let (enc, sig, rows) = d.shown_rows();
        if rows.len() == 0 {
            kit::toast(ctx, kit::Kind::Info, t("Không có dòng nào để xuất"));
            return;
        }
        // Opened before the dialog: a log rotated by a rename meanwhile is still read to its end.
        let mut src = match File::open(&d.read).and_then(|mut f| sig.check(&mut f).map(|_| f)) {
            Ok(f) => f,
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được file: {e}")));
                return;
            }
        };
        let stem = d.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "log".into());
        let name = if d.job.is_some() { format!("{stem}-filtered.log") } else { format!("{stem}-copy.log") };
        let mut dlg = rfd::FileDialog::new().set_title(t("Xuất các dòng đang hiện")).set_file_name(&name).add_filter("Log", &["log", "txt"]);
        if let Some(dir) = d.path.parent() {
            dlg = dlg.set_directory(dir);
        }
        let Some(dest) = dlg.save_file() else { return };
        let same = match (std::fs::canonicalize(&d.path), std::fs::canonicalize(&dest)) {
            (Ok(a), Ok(b)) => a == b,
            _ => d.path == dest,
        };
        if same {
            kit::toast(ctx, kit::Kind::Error, t("Không thể ghi đè chính file log đang xem: chọn tên khác"));
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.exporting = Some(cancel.clone());
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("logview-export".into()).spawn(move || {
            match export_rows(&mut src, &sig, enc, &rows, &dest, &cancel) {
                Ok(n) => kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã xuất {} dòng vào {}", fmt_count(n as u64), dest.display()))),
                Err(e) => kit::toast(&ctx, kit::Kind::Error, tf(format!("Không xuất được: {e}"))),
            }
            // Tells the page the export ended.
            cancel.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    fn pick(&mut self, ctx: &egui::Context) {
        let mut d = rfd::FileDialog::new().set_title(t("Mở file log")).add_filter("Log", &["log", "txt", "json", "jsonl", "ndjson", "out", "err", "gz"]).add_filter(t("Tất cả file"), &["*"]);
        if let Some(dir) = self.recent.first().and_then(|r| Path::new(r).parent()) {
            d = d.set_directory(dir);
        }
        if let Some(path) = d.pick_file() {
            self.open(path, ctx);
        }
    }

    fn open(&mut self, path: PathBuf, ctx: &egui::Context) {
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => {}
            Ok(_) => {
                kit::toast(ctx, kit::Kind::Error, t("Đây không phải là file"));
                return;
            }
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được file: {e}")));
                return;
            }
        }
        push_recent(&mut self.recent, &path.to_string_lossy());
        self.save();
        // The arrows and Page Down work at once, without a click in the log first.
        ctx.memory_mut(|m| m.request_focus(view_id()));
        // Already open: show that tab.
        if let Some(i) = self.docs.iter().position(|d| d.path == path || d.path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy())) {
            self.switch_tab(i);
            return;
        }
        if self.docs.len() >= MAX_TABS {
            let oldest = if self.cur == 0 { 1 } else { 0 };
            self.close_tab(oldest);
            kit::toast(ctx, kit::Kind::Info, tf(format!("Tối đa {MAX_TABS} thẻ: đã đóng thẻ cũ nhất")));
        }
        let key = path.to_string_lossy().into_owned();
        let marks: BTreeSet<u64> = self.marks.iter().find(|(p, _)| p.eq_ignore_ascii_case(&key)).map(|(_, v)| v.iter().copied().collect()).unwrap_or_default();
        if let Some(d) = self.docs.get_mut(self.cur) {
            d.follow = self.follow;
        }
        self.docs.push(Doc::open(path, ctx, marks));
        self.cur = self.docs.len() - 1;
        self.tab_reveal = true;
        self.follow = false;
        self.goto.clear();
    }

    /// The tab strip, shown once two or more files are open.
    fn tab_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut pick = None;
        let mut close = None;
        let reveal = std::mem::take(&mut self.tab_reveal);
        kit::toolbar_frame(p).inner_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("tb-logview-tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    // The strip has no scroll bar: the wheel moves it.
                    if ui.rect_contains_pointer(ui.clip_rect()) {
                        let dy = ui.input(|i| i.smooth_scroll_delta.y);
                        if dy != 0.0 {
                            ui.scroll_with_delta(Vec2::new(dy, 0.0));
                        }
                    }
                    for (i, d) in self.docs.iter().enumerate() {
                        let on = i == self.cur;
                        // Cut in the middle: rotated logs differ at the end of their names.
                        let name = kit::elide_middle(ui, &d.name(), 180.0, 12.5);
                        let font = FontId::proportional(12.5);
                        let tw = ui.fonts_mut(|f| f.layout_no_wrap(name.clone(), font.clone(), p.fg).size().x);
                        let marks = d.marks.len();
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw + 44.0, 30.0), Sense::click());
                        if on && reveal {
                            resp.scroll_to_me(None);
                        }
                        let (h, _) = kit::anim(ui, &resp);
                        let fill = if on { kit::accent_bg(p) } else { kit::mix(p.bg2, p.bg3, h) };
                        let stroke = if on { p.accent } else { crate::theme::border2(p) };
                        ui.painter().rect(rect, 7.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
                        ui.painter().text(egui::pos2(rect.left() + 10.0, rect.center().y), egui::Align2::LEFT_CENTER, &name, font, if on { p.fg } else { p.fg2 });
                        let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 15.0, rect.center().y), Vec2::splat(18.0));
                        let xresp = ui.interact(xr, egui::Id::NULL.with(("tb-logview-tabx", i)), Sense::click());
                        if xresp.hovered() {
                            ui.painter().rect_filled(xr, 4.0, p.bg3);
                        }
                        crate::icons::paint(ui, xr.shrink(3.0), "x", 12.0, if xresp.hovered() { p.fg } else { p.fg3 });
                        kit::focus_ring(ui, p, &resp, rect, 7.0);
                        kit::focus_ring(ui, p, &xresp, xr, 4.0);
                        let mut tip = d.path.to_string_lossy().into_owned();
                        if marks > 0 {
                            tip += &tf(format!("\n{marks} dấu trang"));
                        }
                        if xresp.on_hover_text(t("Đóng thẻ (Ctrl+W)")).clicked() || resp.middle_clicked() {
                            close = Some(i);
                        } else if resp.on_hover_text(tip).clicked() {
                            pick = Some(i);
                        }
                    }
                });
            });
        });
        if let Some(i) = close {
            self.close_tab(i);
        } else if let Some(i) = pick {
            self.switch_tab(i);
            ui.ctx().memory_mut(|m| m.request_focus(view_id()));
        }
    }

    /// The highlight rules window.
    fn rules_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.rules_open {
            return;
        }
        let mut open = true;
        let mut changed = false;
        let mut remove = None;
        let mut swap: Option<(usize, usize)> = None;
        egui::Window::new(t("Quy tắc tô màu"))
            .id(egui::Id::NULL.with("tb-logview-rules"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.label(RichText::new(t("Mỗi đoạn khớp regex được tô nền bằng màu đã chọn (không phân biệt hoa thường; quy tắc trên được ưu tiên). Kết quả tìm kiếm luôn ưu tiên nhất.")).size(12.0).color(p.fg2));
                ui.add_space(6.0);
                if self.rules.is_empty() {
                    ui.label(RichText::new(t("Chưa có quy tắc nào.")).color(p.fg3));
                }
                let n = self.rules.len();
                // Many rules scroll: the window grew past the screen, its buttons with it.
                egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 260.0).max(120.0)).show(ui, |ui| for i in 0..n {
                    let err = self.rules_err.get(i).cloned().flatten();
                    let r = &mut self.rules[i];
                    ui.horizontal(|ui| {
                        // The check box and the colour are centred on the taller text box.
                        ui.set_min_height(30.0);
                        ui.spacing_mut().interact_size.y = 30.0;
                        ui.spacing_mut().item_spacing.x = 4.0;
                        changed |= ui.checkbox(&mut r.on, "").on_hover_text(t("Bật / tắt quy tắc")).changed();
                        changed |= ui.color_edit_button_srgb(&mut r.color).changed();
                        let mut te = egui::TextEdit::singleline(&mut r.pattern).align(egui::Align2::LEFT_CENTER).hint_text(t("regex, vd: user_id=\\d+")).font(FontId::monospace(12.5)).desired_width((ui.available_width() - 88.0).max(120.0)).min_size(egui::vec2(0.0, 30.0));
                        if err.is_some() {
                            te = te.text_color(kit::RED);
                        }
                        let resp = ui.add(te);
                        changed |= resp.changed();
                        if let Some(e) = &err {
                            resp.on_hover_text(tf(format!("Regex không hợp lệ: {e}")));
                        }
                        ui.add_enabled_ui(i > 0, |ui| {
                            if kit::icon_btn(ui, p, "arrow-up", t("Lên trên (ưu tiên hơn)")).clicked() {
                                swap = Some((i, i - 1));
                            }
                        });
                        ui.add_enabled_ui(i + 1 < n, |ui| {
                            if kit::icon_btn(ui, p, "arrow-down", t("Xuống dưới")).clicked() {
                                swap = Some((i, i + 1));
                            }
                        });
                        if kit::icon_btn(ui, p, "trash", t("Xoá quy tắc")).clicked() {
                            remove = Some(i);
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(self.rules.len() < MAX_RULES, |ui| {
                        if kit::btn(ui, p, "plus", t("Thêm quy tắc")).clicked() {
                            self.rules.push(HlRule { pattern: String::new(), color: RULE_COLORS[self.rules.len() % RULE_COLORS.len()], on: true });
                            changed = true;
                        }
                    });
                    if self.rules.is_empty() && kit::btn(ui, p, "zap", t("Thêm vài mẫu")).on_hover_text(t("Địa chỉ IP, UUID, lỗi mạng, thời gian ms")).clicked() {
                        self.rules = sample_rules();
                        changed = true;
                    }
                });
            });
        if let Some(i) = remove {
            self.rules.remove(i);
            changed = true;
        }
        if let Some((a, b)) = swap {
            self.rules.swap(a, b);
            changed = true;
        }
        if changed {
            (self.rules_re, self.rules_err) = compile_rules(&self.rules);
            self.rules_dirty = true;
        }
        if !open {
            self.rules_open = false;
        }
        // Written when the window closes, not on every key.
        if !self.rules_open && self.rules_dirty {
            self.rules_dirty = false;
            self.save();
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        kit::toolbar_frame(p).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let narrow = ui.available_width() < NARROW;
                // With tabs on a narrow page, one row: the tab says the name and closes the file.
                let tiny = ui.available_width() < TINY && !self.docs.is_empty();
                let compact = narrow && self.docs.len() > 1;
                let icons = compact || tiny;
                let mut rb = None;
                group(ui, p, "open", true, |ui| {
                    if kit::btn(ui, p, "folder", if icons { "" } else { t("Mở file") }).on_hover_text(if icons { format!("{} (Ctrl+O)", t("Mở file")) } else { "Ctrl+O".into() }).clicked() {
                        self.pick(&ctx);
                    }
                    let b = kit::btn(ui, p, "history", if icons { "" } else { t("Gần đây") });
                    rb = Some(if icons { b.on_hover_text(t("Gần đây")) } else { b });
                });
                let Some(rb) = rb else { return };
                let mut open = None;
                let mut forget = None;
                egui::Popup::menu(&rb).show(|ui| {
                    ui.set_min_width(320.0);
                    if self.recent.is_empty() {
                        ui.label(RichText::new(t("Chưa có file nào")).color(p.fg3));
                    }
                    for (i, r) in self.recent.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if kit::icon_btn(ui, p, "x", t("Bỏ khỏi danh sách")).clicked() {
                                forget = Some(i);
                            }
                            let name = Path::new(r).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.clone());
                            // A very long name would stretch the menu across the window.
                            if ui.selectable_label(false, kit::elide_middle(ui, &name, 420.0, 13.0)).on_hover_text(r).clicked() {
                                open = Some(PathBuf::from(r));
                            }
                        });
                    }
                    if !self.recent.is_empty() {
                        ui.separator();
                        if ui.button(t("Xoá danh sách")).clicked() {
                            forget = Some(usize::MAX);
                        }
                    }
                });
                if let Some(i) = forget {
                    if i == usize::MAX { self.recent.clear() } else { self.recent.remove(i); }
                    self.save();
                }
                if let Some(pth) = open {
                    self.open(pth, &ctx);
                }
                let Some(doc) = self.docs.get(self.cur) else { return };
                let name = doc.name();
                let w = (ui.available_width() - if tiny { 160.0 } else if narrow { 310.0 } else { 800.0 }).clamp(80.0, 420.0);
                group(ui, p, "name", false, |ui| {
                    if !compact {
                        let short = kit::elide_middle(ui, &name, w, 13.5);
                        ui.add(egui::Label::new(RichText::new(short).size(13.5).strong().color(p.fg)).wrap_mode(egui::TextWrapMode::Extend)).on_hover_text(doc.path.to_string_lossy());
                    }
                    if kit::icon_btn(ui, p, "copy", t("Sao chép đường dẫn")).clicked() {
                        ctx.copy_text(doc.path.to_string_lossy().into_owned());
                        kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép đường dẫn"));
                    }
                    if kit::icon_btn(ui, p, "folder", t("Mở thư mục chứa")).clicked() {
                        reveal_file(&ctx, &doc.path);
                    }
                });
                group(ui, p, "view", false, |ui| {
                    // A toggle, as an icon when the page is very narrow.
                    let toggle = |ui: &mut egui::Ui, icon: &str, label: &str, on: bool, dot: Option<Color32>, tip: &str| {
                        if tiny { kit::icon_btn_on(ui, p, icon, &format!("{label}\n{tip}"), on) } else { chip(ui, p, label, on, dot, tip) }
                    };
                    if toggle(ui, "wrap", t("Ngắt dòng"), self.wrap, None, t("Ngắt các dòng dài theo chiều rộng")).clicked() {
                        self.wrap = !self.wrap;
                        self.save();
                    }
                    if toggle(ui, "arrow-down", t("Theo dõi"), self.follow, Some(kit::GREEN), t("Như tail -f: luôn cuộn tới dòng mới nhất (Ctrl+End). Cuộn lên hoặc di chuyển con trỏ sẽ dừng theo dõi.")).clicked() {
                        self.follow = !self.follow;
                    }
                    if toggle(ui, "activity", t("Biểu đồ"), self.hist_open, None, t("Biểu đồ số dòng theo mức log và thời gian (cần dòng có dấu thời gian). Bấm một cột để lọc theo khoảng thời gian đó.")).clicked() {
                        self.hist_open = !self.hist_open;
                        self.save();
                    }
                });
                group(ui, p, "tools", false, |ui| {
                    self.marks_menu(ui, p, &ctx, narrow);
                    let nr = self.rules.iter().filter(|r| r.on && !r.pattern.is_empty()).count();
                    let rl = match (narrow, nr) {
                        (true, 0) => String::new(),
                        (true, _) => nr.to_string(),
                        (false, 0) => t("Tô màu").to_string(),
                        (false, _) => tf(format!("Tô màu ({nr})")),
                    };
                    if kit::btn(ui, p, "palette", &rl).on_hover_text(t("Quy tắc tô màu: regex → màu")).clicked() {
                        self.rules_open = !self.rules_open;
                    }
                    let busy = self.exporting.is_some();
                    let filtered = self.docs.get(self.cur).is_some_and(|d| d.job.is_some());
                    let tip = if filtered { t("Lưu các dòng khớp bộ lọc ra một file mới (Ctrl+Shift+S)") } else { t("Lưu mọi dòng ra một file mới (Ctrl+Shift+S)") };
                    let el = if narrow { "" } else if busy { t("Đang xuất…") } else { t("Xuất…") };
                    if row_btn(ui, p, !busy, "export", el, if narrow { 30.0 } else { 110.0 }).on_hover_text(tip).on_disabled_hover_text(t("Đang xuất…")).clicked() {
                        self.export(&ctx);
                    }
                    crate::icons::show(ui, "keyboard", 16.0, p.fg3).on_hover_text(t(
                        "Phím tắt:\nCtrl+O  mở file · Ctrl+W  đóng thẻ\nCtrl+Tab / Ctrl+Shift+Tab  chuyển thẻ\nCtrl+F  lọc · F3 / Shift+F3  kết quả tiếp / trước\nCtrl+G  tới dòng\nCtrl+F2  đánh dấu dòng · F2 / Shift+F2  dấu trang tiếp / trước\nKéo trong một dòng, hoặc bấm đúp một từ  chọn chữ\nCtrl+C  sao chép phần đã chọn · Ctrl+A  chọn hết\nEnter  mở / gập JSON · Esc  bỏ chọn\nCtrl+Home  đầu file · Ctrl+End  cuối file và theo dõi\nCtrl+Shift+S  xuất các dòng đang hiện",
                    ));
                    if !compact && kit::btn(ui, p, "x", "").on_hover_text(t("Đóng file (Ctrl+W)")).clicked() {
                        self.close_tab(self.cur);
                    }
                });
            });
        });
    }

    /// The bookmarks button: a list of the marked lines with their text; a click jumps there.
    fn marks_menu(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, narrow: bool) {
        let Some(doc) = self.docs.get_mut(self.cur) else { return };
        let n = doc.marks.len();
        let label = match (narrow, n) {
            (true, 0) => String::new(),
            (true, _) => n.to_string(),
            (false, 0) => t("Dấu trang").to_string(),
            (false, _) => tf(format!("Dấu trang ({n})")),
        };
        let rb = kit::btn(ui, p, "pin", &label).on_hover_text(t("Ctrl+F2 đánh dấu dòng đang chọn · F2 / Shift+F2 tới dấu tiếp / trước"));
        let mut jump = None;
        let mut clear = false;
        let mut toggle = false;
        // Clearing every bookmark has no undo: the first click only arms it.
        let mut armed = self.marks_clear_armed;
        // Stays open on a click inside, so the second click of the clear lands in it.
        let shown = egui::Popup::menu(&rb).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(360.0);
            ui.set_max_width(520.0);
            if kit::btn(ui, p, "pin", t("Đánh dấu / bỏ dòng đang chọn")).on_hover_text("Ctrl+F2").clicked() {
                toggle = true;
                ui.close();
            }
            ui.separator();
            if doc.marks.is_empty() {
                ui.label(RichText::new(t("Chưa có dấu trang nào.")).color(p.fg3));
                return;
            }
            let shared = doc.shared.clone();
            let ix = shared.index.read().unwrap();
            let marks: Vec<u64> = doc.marks.iter().copied().collect();
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for l in marks {
                    let text = doc.line(&ix, l).text.chars().take(160).collect::<String>();
                    let r = ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{:>6}", fmt_count(l + 1))).monospace().color(p.accent));
                        ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(p.fg2)).truncate().selectable(false).sense(Sense::click()))
                    });
                    if r.inner.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        jump = Some(l);
                        ui.close();
                    }
                }
            });
            drop(ix);
            ui.separator();
            if armed {
                let b = egui::Button::new(RichText::new(tf(format!("Bấm lần nữa để xoá {n} dấu trang"))).color(kit::RED));
                if ui.add(b).on_hover_text(t("Không hoàn tác được")).clicked() {
                    clear = true;
                    armed = false;
                    ui.close();
                }
            } else if ui.button(t("Xoá mọi dấu trang của file này")).clicked() {
                armed = true;
            }
        });
        // Closing the menu disarms the clear.
        self.marks_clear_armed = armed && shown.is_some();
        if let Some(l) = jump {
            doc.sel = Some((l, l));
            doc.reveal = true;
            self.follow = false;
            ctx.memory_mut(|m| m.request_focus(view_id()));
        }
        if clear {
            doc.marks.clear();
            self.save_marks();
        } else if toggle {
            self.toggle_mark(ctx);
        }
    }

    /// The "go to line" box of the filter bar.
    fn goto_box(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        group(ui, p, "goto", false, |ui| {
            let g = ui.add(egui::TextEdit::singleline(&mut self.goto).id(goto_id()).hint_text(t("Tới dòng… (Ctrl+G)")).desired_width(150.0).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
            if g.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                // The view takes the focus in this same frame: it must not see this Enter
                // too (it would open the JSON of the line jumped to).
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                match parse_line_no(&self.goto) {
                    Some(n) => {
                        if let Some(d) = self.docs.get_mut(self.cur) {
                            let max = d.shared.index.read().unwrap().lines().saturating_sub(1);
                            let n = n.min(max);
                            d.sel = Some((n, n));
                            d.reveal = true;
                            self.follow = false;
                            ctx.memory_mut(|m| m.request_focus(view_id()));
                        }
                    }
                    None => kit::toast(ctx, kit::Kind::Error, t("Số dòng không hợp lệ")),
                }
            }
        });
    }

    fn filter_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let mut nav: Option<bool> = None;
        kit::toolbar_frame(p).inner_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let avail = ui.available_width();
                let narrow = avail < NARROW;
                // A narrow page gives the two boxes the whole row, less the buttons beside them.
                let tiny = avail < TINY;
                let show = !tiny || self.more;
                let (w, ex_w) = if tiny {
                    (avail - 62.0, avail - 82.0)
                } else if narrow {
                    let boxes = avail - 122.0;
                    ((boxes * 0.6).max(140.0), (boxes * 0.4).max(100.0))
                } else {
                    let w = (avail * 0.28).clamp(140.0, 320.0);
                    (w, (w * 0.6).max(120.0))
                };
                group(ui, p, "text", true, |ui| {
                    // Which box holds the bad regex (only looked at while there is an error).
                    let bad_query = self.filter_err.is_some() && spec_pattern(&self.spec, &self.spec.query).is_err();
                    let bad_ex = self.filter_err.is_some() && spec_pattern(&self.spec, &self.spec.exclude).is_err();
                    let mut te = egui::TextEdit::singleline(&mut self.spec.query).id(filter_id()).hint_text(t("Lọc theo văn bản…  (Ctrl+F)")).desired_width(w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER).font(FontId::monospace(12.5));
                    if bad_query {
                        te = te.text_color(kit::RED);
                    }
                    let r = ui.add(te);
                    if let Some(e) = self.filter_err.as_ref().filter(|_| bad_query) {
                        ui.painter().rect_stroke(r.rect, 4.0, Stroke::new(1.5, kit::RED), egui::StrokeKind::Inside);
                        r.clone().on_hover_text(tf(format!("Regex không hợp lệ: {e}")));
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        nav = Some(!ui.input(|i| i.modifiers.shift));
                        r.request_focus();
                    }
                    // Escape takes the focus away before the widget runs: look at lost_focus.
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        self.spec.query.clear();
                    }
                    // A filter the user settled on (Enter, or left the box) goes to the history; on
                    // coming back to the box, with the switches and levels set since.
                    if r.lost_focus() || r.gained_focus() {
                        self.keep_query();
                    }
                    let hb = ui.add_enabled(!self.queries.is_empty(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "history", t("Bộ lọc đã dùng"))).on_disabled_hover_text(t("Chưa có bộ lọc nào: nhập văn bản rồi bấm Enter"));
                    if hb.clicked() {
                        self.keep_query();
                    }
                    let mut pick_q: Option<SavedQuery> = None;
                    let mut forget_q = false;
                    egui::Popup::menu(&hb).show(|ui| {
                        ui.set_min_width(260.0);
                        ui.set_max_width(460.0);
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for s in &self.queries {
                                let extras = s.extras();
                                let mut tip = if s.regex { tf(format!("Regex: {}", s.q)) } else { s.q.clone() };
                                let mut text = egui::text::LayoutJob::default();
                                let fmt = |size: f32, color: Color32| egui::TextFormat { font_id: FontId::monospace(size), color, valign: egui::Align::Center, ..Default::default() };
                                text.append(&kit::elide(ui, &s.q, if extras.is_empty() { 400.0 } else { 220.0 }, 12.5), 0.0, fmt(12.5, if s.regex { p.accent } else { p.fg }));
                                if !extras.is_empty() {
                                    text.append(&kit::elide(ui, &extras, 170.0, 11.0), 12.0, fmt(11.0, p.fg2));
                                    tip += &format!("\n{extras}");
                                }
                                if ui.selectable_label(s.is_set(&self.spec), text).on_hover_text(tip).clicked() {
                                    pick_q = Some(s.clone());
                                    ui.close();
                                }
                            }
                        });
                        ui.separator();
                        if ui.button(t("Xoá lịch sử lọc")).clicked() {
                            forget_q = true;
                            ui.close();
                        }
                    });
                    if let Some(s) = pick_q {
                        s.put(&mut self.spec);
                    }
                    if forget_q {
                        self.queries.clear();
                        self.save();
                    }
                    if tiny {
                        // Accent also while something hidden there is at work.
                        let set = !self.spec.exclude.is_empty() || self.spec.regex || self.spec.case || self.spec.levels.iter().any(|l| !l) || self.spec.context > 0 || self.highlight || !self.time_from.is_empty() || !self.time_to.is_empty();
                        let tip = if self.more { t("Thu gọn các bộ lọc") } else { t("Hiện mọi bộ lọc: loại trừ, regex, mức log, thời gian…") };
                        if kit::icon_btn_on(ui, p, "sliders", tip, set || self.more).clicked() {
                            self.more = !self.more;
                        }
                    }
                    if !show {
                        return;
                    }
                    let mut te = egui::TextEdit::singleline(&mut self.spec.exclude).id(egui::Id::NULL.with("tb-logview-exclude")).hint_text(t("Loại trừ…")).desired_width(ex_w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER).font(FontId::monospace(12.5));
                    if bad_ex {
                        te = te.text_color(kit::RED);
                    }
                    let xr = ui.add(te);
                    if !self.spec.exclude.is_empty() && !bad_ex {
                        // Shows that lines are being hidden, even when the box is out of focus.
                        ui.painter().rect_stroke(xr.rect, 4.0, Stroke::new(1.0, AMBER), egui::StrokeKind::Inside);
                    }
                    if bad_ex {
                        ui.painter().rect_stroke(xr.rect, 4.0, Stroke::new(1.5, kit::RED), egui::StrokeKind::Inside);
                    }
                    if xr.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        self.spec.exclude.clear();
                    }
                    if xr.lost_focus() {
                        self.keep_query();
                    }
                    match self.filter_err.as_ref().filter(|_| bad_ex) {
                        Some(e) => xr.on_hover_text(tf(format!("Regex không hợp lệ: {e}"))),
                        None => xr.on_hover_text(t("Ẩn các dòng khớp ô này (văn bản, hoặc regex khi bật .*), vd: healthcheck. Esc để xoá.")),
                    };
                    if chip(ui, p, ".*", self.spec.regex, None, t("Biểu thức chính quy (regex)")).clicked() {
                        self.spec.regex = !self.spec.regex;
                    }
                    if chip(ui, p, "Aa", self.spec.case, None, t("Phân biệt hoa thường")).clicked() {
                        self.spec.case = !self.spec.case;
                    }
                });
                if !show {
                    return;
                }
                group(ui, p, "levels", false, |ui| {
                    for (k, lv) in LEVELS.iter().enumerate() {
                        let r = chip(ui, p, lv.name(), self.spec.levels[k], Some(lv.color(p)), t("Bấm để bật/tắt, Alt+bấm để chỉ hiện mức này"));
                        if r.clicked() {
                            if ui.input(|i| i.modifiers.alt) {
                                let solo = self.spec.levels.iter().enumerate().all(|(j, on)| *on == (j == k));
                                self.spec.levels = if solo { [true; 5] } else { std::array::from_fn(|j| j == k) };
                            } else {
                                self.spec.levels[k] = !self.spec.levels[k];
                            }
                        }
                    }
                });
                // Wide: the filters stay together and the jump comes last. Narrow: it fills the row of levels.
                if narrow {
                    self.goto_box(ui, p, &ctx);
                }
                group(ui, p, "mode", false, |ui| {
                    let n = self.spec.context;
                    let label = format!("±{n}");
                    let cr = chip(ui, p, &label, n > 0, None, t("Dòng ngữ cảnh: hiện thêm vài dòng trước và sau mỗi dòng khớp (như grep -C), để thấy cả stack trace quanh lỗi"));
                    let mut picked = None;
                    egui::Popup::menu(&cr).show(|ui| {
                        ui.set_min_width(170.0);
                        for k in CONTEXT_STEPS {
                            let text = if k == 0 { t("Không có ngữ cảnh").to_string() } else { tf(format!("±{k} dòng")) };
                            if ui.selectable_label(n == k, text).clicked() {
                                picked = Some(k);
                                ui.close();
                            }
                        }
                    });
                    if let Some(k) = picked.filter(|k| *k != n) {
                        self.spec.context = k;
                        self.save();
                    }
                    let mut mode = if self.highlight { Mode::Highlight } else { Mode::Only };
                    if kit::seg(ui, p, &mut mode, &[(Mode::Only, t("Chỉ dòng khớp")), (Mode::Highlight, t("Tô sáng"))]) {
                        self.highlight = mode == Mode::Highlight;
                        if let Some(d) = self.docs.get_mut(self.cur) {
                            d.keep_place();
                        }
                        self.save();
                    }
                    let has_filter = self.spec.active();
                    let none = t("Chưa có bộ lọc: nhập văn bản, chọn mức log hoặc khoảng thời gian");
                    if row_btn(ui, p, has_filter, "chevron-left", "", 30.0).on_hover_text(t("Kết quả trước (Shift+F3)")).on_disabled_hover_text(none).clicked() {
                        nav = Some(false);
                    }
                    if row_btn(ui, p, has_filter, "chevron-right", "", 30.0).on_hover_text(t("Kết quả tiếp (F3)")).on_disabled_hover_text(none).clicked() {
                        nav = Some(true);
                    }
                });
                group(ui, p, "time", false, |ui| {
                    let tip = t("Khoảng thời gian (theo dấu thời gian đầu dòng; dòng không có dấu thời gian đi theo dòng trước nó).\nVí dụ: 2024-05-01 · 2024-05-01 10:00 · 2024-05-01T10:00:30 · 10:00 · 10:00:30.5\nNhận ISO 8601, 2024/05/01 …, [01/May/2024:10:00:00] (Apache), May  1 10:00:00 (syslog), 10:00:00.\nĐể trống một đầu: không giới hạn.");
                    // Wide enough for a full stamp; on a narrow page only once one is typed (before that as
                    // wide as the hint, so the boxes stay on the row of the mode switch).
                    let typed = self.time_from.len().max(self.time_to.len());
                    let hints = [t("Từ thời điểm…"), t("Đến…")];
                    let hint_w = hints.map(|h| ui.fonts_mut(|f| f.layout_no_wrap(h.to_string(), FontId::proportional(13.0), p.fg).size().x) + 24.0);
                    for (k, txt) in [(0, &mut self.time_from), (1, &mut self.time_to)] {
                        let bad = if k == 0 { self.time_bad.0 } else { self.time_bad.1 };
                        let hint = hints[k];
                        let time_w = if avail >= 690.0 || typed > 10 { 172.0 } else if typed > 0 { 100.0 } else { hint_w[k].max(80.0) };
                        let mut te = egui::TextEdit::singleline(txt).hint_text(hint).id(egui::Id::NULL.with(("tb-logview-time", k))).desired_width(time_w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER).font(FontId::monospace(12.0));
                        if bad {
                            te = te.text_color(kit::RED);
                        }
                        let r = ui.add(te);
                        if bad {
                            ui.painter().rect_stroke(r.rect, 4.0, Stroke::new(1.5, kit::RED), egui::StrokeKind::Inside);
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                            txt.clear();
                        }
                        r.on_hover_text(if bad { tf(format!("Không hiểu thời điểm này.\n{tip}")) } else { tip.to_string() });
                    }
                    let cb = kit::icon_btn(ui, p, "clock", t("Khoảng cuối log: tính lùi từ dòng cuối cùng"));
                    let mut back = None;
                    egui::Popup::menu(&cb).show(|ui| {
                        ui.set_min_width(150.0);
                        for (ms, label) in [(300_000, t("5 phút cuối")), (900_000, t("15 phút cuối")), (3_600_000, t("1 giờ cuối")), (86_400_000, t("24 giờ cuối"))] {
                            if ui.selectable_label(false, label).clicked() {
                                back = Some(ms);
                                ui.close();
                            }
                        }
                    });
                    if let (Some(ms), Some(d)) = (back, self.docs.get_mut(self.cur)) {
                        match d.last_stamp() {
                            // No end: the lines still to come are shown too.
                            Some(ts) => (self.time_from, self.time_to) = (fmt_ts(back_from(ts, ms)), String::new()),
                            None => kit::toast(&ctx, kit::Kind::Info, t("Không thấy dấu thời gian ở các dòng cuối")),
                        }
                    }
                    if typed > 0 && kit::icon_btn(ui, p, "x", t("Bỏ khoảng thời gian")).clicked() {
                        self.time_from.clear();
                        self.time_to.clear();
                    }
                });
                if !narrow {
                    self.goto_box(ui, p, &ctx);
                }
            });
        });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, Key::F3)) {
            nav = Some(false);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F3)) {
            nav = Some(true);
        }
        if let Some(fwd) = nav {
            self.next_match(fwd, &ctx);
        }
    }

    /// The level histogram over time of the current file: stacked columns (error at the bottom),
    /// a click sets the time range to that column, Shift+click extends it.
    fn hist_panel(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let Some(doc) = self.docs.get_mut(self.cur) else { return };
        if doc.hist.is_none() {
            let cancel = Arc::new(AtomicBool::new(false));
            let out = Arc::new(Mutex::new(HistOut { generation: u64::MAX, ..Default::default() }));
            let (p2, s2, c2, o2, x2) = (doc.read.clone(), doc.shared.clone(), cancel.clone(), out.clone(), ctx.clone());
            let thread = std::thread::Builder::new().name("logview-hist".into()).spawn(move || hist_worker(p2, s2, c2, o2, x2)).ok().map(|h| h.thread().clone());
            doc.hist = Some(HistJob { cancel, out, thread });
        }
        let total = doc.shared.index.read().unwrap().lines();
        let out = doc.hist.as_ref().map(|h| h.out.clone()).unwrap();
        let (from, to) = (self.spec.from, self.spec.to);
        let mut set: Option<(Ts, Ts, bool)> = None;
        // A low window keeps the room for the log.
        let short = ui.max_rect().height() < 620.0;
        kit::toolbar_frame(p).inner_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let o = out.lock().unwrap();
            let w = ui.available_width();
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.spacing_mut().interact_size.y = 14.0;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, if short { 44.0 } else { 64.0 }), Sense::click());
            ui.painter().rect_filled(rect, 6.0, p.bg2);
            let n = ((w / 7.0) as usize).clamp(10, 160);
            let cols = o.hist.columns(n);
            let mut foot_l = String::new();
            let mut foot_r = String::new();
            match &cols {
                None => {
                    let msg = if o.caught_up { t("Không tìm thấy dấu thời gian trong file này (ISO 8601, Apache, syslog, HH:MM:SS…).") } else { t("Đang đếm…") };
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, msg, FontId::proportional(12.5), p.fg3);
                }
                Some((start, cw, cols)) => {
                    let dated = o.hist.dated;
                    let max = cols.iter().map(|c| c.iter().sum::<u32>()).max().unwrap_or(1).max(1) as f32;
                    let inner = rect.shrink2(Vec2::new(4.0, 4.0));
                    let bw = inner.width() / cols.len() as f32;
                    let colors: [Color32; 6] = [Level::Error.color(p), Level::Warn.color(p), Level::Info.color(p), Level::Debug.color(p), Level::Trace.color(p), p.fg3.gamma_multiply(0.45)];
                    // On whole pixels: the seams between stacked bars were drawn as pale lines.
                    let ppp = ui.pixels_per_point();
                    let snap = |v: f32| (v * ppp).round() / ppp;
                    let hover = resp.hover_pos().map(|pos| (((pos.x - inner.left()) / bw).floor().max(0.0) as usize).min(cols.len() - 1));
                    for (i, c) in cols.iter().enumerate() {
                        let x0 = inner.left() + i as f32 * bw;
                        let col_rect = egui::Rect::from_min_size(egui::pos2(x0, inner.top()), Vec2::new(bw, inner.height()));
                        let (cs, ce) = (Ts::from_key(start + i as i64 * cw, dated), Ts::from_key(start + (i as i64 + 1) * cw - 1, dated));
                        let in_range = (from.is_some() || to.is_some()) && ts_in(cs, from, to.or(Some(ce))) && ts_in(ce, from.or(Some(cs)), to);
                        if in_range {
                            ui.painter().rect_filled(col_rect, 0.0, kit::accent_bg(p));
                        }
                        if hover == Some(i) {
                            ui.painter().rect_filled(col_rect, 0.0, p.bg3);
                        }
                        let (bl, br) = (snap(x0), (snap(x0 + bw) - 1.0 / ppp).max(snap(x0) + 1.0 / ppp));
                        let bottom = snap(inner.bottom());
                        let mut y = bottom;
                        let mut sum = 0u32;
                        for (j, &k) in c.iter().enumerate() {
                            if k == 0 {
                                continue;
                            }
                            sum += k;
                            // Every level that is there gets at least a pixel.
                            let up = snap(bottom - sum as f32 / max * inner.height()).min(y - 1.0 / ppp);
                            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(bl, up), egui::pos2(br, y)), 0.0, colors[j]);
                            y = up;
                        }
                    }
                    // The last stamp (to bucket precision), not the end of the last column after it.
                    let end = Ts::from_key(o.hist.span().map_or(*start, |s| s.1 - o.hist.res), dated);
                    foot_l = fmt_ts(Ts::from_key(*start, dated));
                    foot_r = fmt_ts(end);
                    if let Some(i) = hover {
                        let c = cols[i];
                        let (cs, ce) = (Ts::from_key(start + i as i64 * cw, dated), Ts::from_key(start + (i as i64 + 1) * cw - 1, dated));
                        let mut tip = format!("{} → {}\n", fmt_ts(cs), fmt_ts(ce));
                        for (j, lv) in LEVELS.iter().enumerate() {
                            if c[j] > 0 {
                                tip += &format!("{}: {}\n", lv.name(), fmt_count(c[j] as u64));
                            }
                        }
                        if c[5] > 0 {
                            tip += &tf(format!("Không rõ mức: {}\n", fmt_count(c[5] as u64)));
                        }
                        tip += t("Bấm: lọc khoảng này · Shift+bấm: nới khoảng đang lọc");
                        let r = resp.clone().on_hover_text(tip);
                        if r.clicked() {
                            set = Some((cs, ce, ui.input(|i| i.modifiers.shift)));
                        }
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(foot_l).monospace().size(11.0).color(p.fg3));
                let mut mid = Vec::new();
                if let Some(e) = &o.error {
                    mid.push(tf(format!("Không đọc được file: {e}")));
                } else if !o.caught_up && total > 0 {
                    mid.push(tf(format!("đang đếm {:.0}%", o.done as f64 * 100.0 / total as f64)));
                }
                // With no stamp at all the message above has said it.
                if o.hist.no_ts > 0 && cols.is_some() {
                    mid.push(tf(format!("{} dòng đầu không có dấu thời gian", fmt_count(o.hist.no_ts))));
                }
                if !mid.is_empty() {
                    ui.label(RichText::new(mid.join(" · ")).size(11.0).color(p.fg3));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(foot_r).monospace().size(11.0).color(p.fg3));
                });
            });
        });
        if let Some((a, b, extend)) = set {
            let (a, b) = if extend {
                let a = match from {
                    Some(f) if ts_cmp(f, a).is_lt() => f,
                    _ => a,
                };
                let b = match to {
                    Some(e) if ts_cmp(e, b).is_gt() => e,
                    _ => b,
                };
                (a, b)
            } else {
                (a, b)
            };
            self.time_from = fmt_ts(a);
            self.time_to = fmt_ts(b);
        }
    }

    /// Moves the cursor to the next (or previous) matching line.
    fn next_match(&mut self, fwd: bool, ctx: &egui::Context) {
        let Some(doc) = self.docs.get_mut(self.cur) else { return };
        let Some(job) = doc.job.as_ref() else { return };
        let o = job.out.lock().unwrap();
        let cur = doc.sel.map(|s| s.1);
        let done = o.caught_up;
        let hit = step_hit(&o.all_hits(), cur, doc.top_line, fwd);
        drop(o);
        doc.pending = None;
        match hit {
            Some((l, wrapped)) if done || !wrapped => {
                if wrapped && cur != Some(l) {
                    kit::toast(ctx, kit::Kind::Info, if fwd { t("Hết kết quả: quay lại từ đầu file") } else { t("Hết kết quả: quay lại từ cuối file") });
                }
                doc.sel = Some((l, l));
                doc.part = None;
                doc.reveal = true;
                doc.reveal_x = true;
                self.follow = false;
            }
            // Still reading the file: a match may yet come, and the step is made then.
            _ if !done => doc.pending = Some(fwd),
            _ => kit::toast(ctx, kit::Kind::Info, t("Không có dòng nào khớp")),
        }
    }

    fn empty(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let mut open = None;
        let mut pick = false;
        kit::empty_state(ui, p, "file", t("Xem file log"), t("Mở hoặc thả một file log vào đây. File nhiều GB vẫn mở ngay; file chỉ được đọc, không bao giờ bị sửa."), |ui| {
            if ui.add(kit::primary(t("Mở file…"), p).min_size(egui::vec2(120.0, 30.0))).clicked() {
                pick = true;
            }
            if !self.recent.is_empty() {
                ui.add_space(18.0);
                ui.label(RichText::new(t("Mở gần đây")).size(12.0).color(p.fg3));
                ui.add_space(4.0);
                let w = ui.available_width().min(520.0);
                // As many as fit: the page does not scroll (the rest is under "Gần đây").
                let fit = (ui.available_height() / (40.0 + ui.spacing().item_spacing.y)).floor().max(1.0) as usize;
                for r in self.recent.iter().take(fit.min(8)) {
                    let path = Path::new(r);
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.clone());
                    let dir = path.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 40.0), Sense::click());
                    let (h, _) = kit::anim(ui, &resp);
                    if h > 0.0 {
                        ui.painter().rect_filled(rect, 7.0, p.bg3.gamma_multiply(h));
                    }
                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0)), "file", 16.0, p.fg2);
                    let tw = w - 44.0;
                    ui.painter().text(egui::pos2(rect.left() + 36.0, rect.top() + 12.0), egui::Align2::LEFT_CENTER, kit::elide_middle(ui, &name, tw, 13.0), FontId::proportional(13.0), p.fg);
                    ui.painter().text(egui::pos2(rect.left() + 36.0, rect.top() + 28.0), egui::Align2::LEFT_CENTER, kit::elide_middle(ui, &dir, tw, 11.0), FontId::proportional(11.0), p.fg3);
                    if resp.on_hover_text(r).clicked() {
                        open = Some(PathBuf::from(r));
                    }
                }
            }
        });
        if pick {
            self.pick(&ctx);
        }
        if let Some(pth) = open {
            self.open(pth, &ctx);
        }
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // The bar is one line: a narrow page leaves out the encoding and the tab number, which
        // would otherwise run under the items on the right.
        let narrow = ui.available_width() < 640.0;
        let tabs = self.docs.len();
        let Some(doc) = self.docs.get_mut(self.cur) else { return };
        let shared = doc.shared.clone();
        let ix = shared.index.read().unwrap();
        let mut left = vec![tf(format!("{} dòng log", fmt_count(ix.lines()))), fmt_size(ix.len)];
        if !narrow {
            left.push(ix.enc.label().to_string());
        }
        if !ix.indexing && ix.scanned < ix.len {
            left.push(t("Chưa đọc được hết file").to_string());
        }
        if ix.indexing && ix.len > 0 {
            left.push(tf(format!("Đang lập chỉ mục {:.0}%", ix.scanned as f64 * 100.0 / ix.len as f64)));
        }
        // Every line shows while a pattern is bad: say that nothing is filtered.
        if self.filter_err.is_some() {
            left.push(t("Regex không hợp lệ").to_string());
        }
        let total = ix.lines();
        // The time spanned by a selection of several lines (each end takes the stamp of its line,
        // or of the nearest stamped line above it inside the selection).
        let span = doc.sel.filter(|(a, b)| a != b).and_then(|(a, b)| {
            let (a, b) = (a.min(b), a.max(b));
            let ta = doc.stamp_near(&ix, a, 0)?;
            let tb = doc.stamp_near(&ix, b, a)?;
            ts_delta(ta, tb)
        });
        drop(ix);
        if let Some(j) = &doc.job {
            let o = j.out.lock().unwrap();
            let mut s = tf(format!("{} dòng khớp", fmt_count(o.hit_count())));
            if o.with_context && o.rows() > o.hit_count() {
                s += &tf(format!(" (+{} dòng ngữ cảnh)", fmt_count(o.rows() - o.hit_count())));
            }
            if let Some(e) = &o.error {
                s += &format!(" · {}", tf(format!("Không đọc được file: {e}")));
            } else if !o.caught_up && total > 0 {
                s += &tf(format!(" (đang lọc {:.0}%)", o.done as f64 * 100.0 / total as f64));
            }
            left.push(s);
            let long = o.long + o.tail_long as u64;
            if long > 0 {
                left.push(tf(format!("Chỉ tìm trong 256 KB đầu của {} dòng quá dài", fmt_count(long))));
            }
        }
        let mut right = Vec::new();
        if let Some((a, b)) = doc.sel {
            let mut n = a.abs_diff(b) + 1;
            if let Some(j) = &doc.job {
                let o = j.out.lock().unwrap();
                if !self.highlight {
                    // The lines between that the filter hides are neither shown nor copied.
                    n = o.rows_between(a.min(b), a.max(b)).max(1);
                }
                if let Some(i) = o.hit_no(b).filter(|_| a == b && !narrow) {
                    right.push(tf(format!("Kết quả {} / {}", fmt_count(i), fmt_count(o.hit_count()))));
                }
            }
            right.push(if n == 1 { tf(format!("Dòng {}", fmt_count(b + 1))) } else { tf(format!("Đã chọn {} dòng", fmt_count(n))) });
        }
        if let Some((_, a, b)) = doc.part() {
            right.push(tf(format!("Đã chọn {} ký tự", fmt_count((b - a) as u64))));
        }
        if let Some(ms) = span {
            right.push(tf(format!("Khoảng thời gian {}", fmt_dur(ms))));
        }
        if !doc.marks.is_empty() {
            right.push(tf(format!("{} dấu trang", doc.marks.len())));
        }
        if tabs > 1 && !narrow {
            right.push(tf(format!("Thẻ {} / {}", self.cur + 1, tabs)));
        }
        if self.follow {
            right.push(t("Đang theo dõi").to_string());
        }
        kit::status_bar(ui, p, &left, &right);
    }

    /// The log lines: virtual rows drawn by hand, a gutter with line numbers and level marks,
    /// and a scroll bar.
    fn view(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let follow = &mut self.follow;
        let wrap = self.wrap;
        let only = !self.highlight;
        let rules = &self.rules_re;
        let mut mark_toggle: Option<u64> = None;
        let Some(doc) = self.docs.get_mut(self.cur) else { return };
        let shared = doc.shared.clone();
        let ix = shared.index.read().unwrap();
        // New data repaints from the worker; only the indexing progress needs a tick.
        if ix.indexing {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let mut rect = ui.available_rect_before_wrap();
        let outer = rect;
        let mut clear_filter = false;
        ui.painter().rect_filled(rect, 0.0, p.bg);
        if let Some(e) = &ix.error {
            let e = e.clone();
            drop(ix);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                kit::empty_state(ui, p, "alert", t("Không đọc được file"), &e, |_| {});
            });
            return;
        }
        let job_out = doc.job.as_ref().map(|j| j.out.clone());
        let guard = job_out.as_ref().map(|o| o.lock().unwrap());
        // The filter list belongs to the current index (not one from before a rotation).
        let fo = guard.as_deref().filter(|o| o.generation == ix.generation);
        let filtering = doc.job.is_some();
        let rows_only = only && filtering;
        let total: u64 = if rows_only { fo.map_or(0, |o| o.rows()) } else { ix.lines() };
        let row_line = |r: u64| -> Option<u64> { if rows_only { fo.and_then(|o| o.line(r)) } else { (r < total).then_some(r) } };
        let line_row = |l: u64| -> u64 { if rows_only { fo.map_or(0, |o| o.row_of(l)) } else { l } };

        let font = FontId::monospace(12.5);
        let row_h = ui.fonts_mut(|f| f.row_height(&font)) + 4.0;
        let digits = fmt_count(ix.lines().max(1)).len() as f32;
        let char_w = ui.fonts_mut(|f| f.layout_no_wrap("0".into(), font.clone(), p.fg).size().x);
        // Room for the level bar, a bookmark dot, the number and the JSON toggle.
        let gutter = digits * char_w + 44.0;
        let bar_w = 10.0;
        let text_x = rect.left() + gutter + 8.0;
        let text_w = (rect.right() - bar_w - 4.0 - text_x).max(40.0);
        // Lines wider than the view get a horizontal scroll bar under them. `max_w` only grows
        // while the file stays the same, so the bar does not come and go with the lines shown.
        let hbar = !wrap && total > 0 && doc.max_w > text_w;
        if hbar {
            rect.max.y -= bar_w;
        }
        let max_h = (doc.max_w - text_w + 40.0).max(0.0);
        doc.hscroll = if hbar { doc.hscroll.min(max_h) } else { 0.0 };
        // A small window whose controls took all the height: no room for one line.
        if rect.height() < row_h {
            return;
        }

        let id = view_id();
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        ui.advance_cursor_after_rect(outer);
        if resp.clicked() || resp.drag_started() {
            resp.request_focus();
        }
        let focused = resp.has_focus();
        if focused {
            ctx.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: false }));
        }

        let vis = ((rect.height() / row_h).floor() as u64).max(1);

        // Input: wheel, keys, copy.
        let mut copy = false;
        let mut wheel_rows = 0i64;
        if resp.hovered() {
            let d = ui.input(|i| i.smooth_scroll_delta);
            if d.y != 0.0 {
                doc.wheel -= d.y / row_h;
                let whole = doc.wheel.trunc();
                doc.wheel -= whole;
                wheel_rows = whole as i64;
            }
            if !wrap && d.x != 0.0 {
                doc.hscroll = (doc.hscroll - d.x).clamp(0.0, if hbar { max_h } else { 0.0 });
            }
        }
        if focused {
            let (cur_row, has_cur) = match doc.sel {
                Some((_, c)) => (line_row(c), true),
                None => (doc.top, false),
            };
            let mut moved: Option<i64> = None;
            let mut jump: Option<u64> = None;
            let mut to_end = false;
            ui.input(|i| {
                let page = doc.shown.max(1) as i64;
                if i.key_pressed(Key::ArrowDown) {
                    moved = Some(1);
                }
                if i.key_pressed(Key::ArrowUp) {
                    moved = Some(-1);
                }
                if i.key_pressed(Key::PageDown) {
                    moved = Some(page);
                }
                if i.key_pressed(Key::PageUp) {
                    moved = Some(-page);
                }
                if i.key_pressed(Key::Home) && i.modifiers.command {
                    jump = Some(0);
                }
                if i.key_pressed(Key::End) && i.modifiers.command {
                    jump = Some(total.saturating_sub(1));
                    to_end = true;
                }
                if i.key_pressed(Key::ArrowLeft) && !wrap {
                    doc.hscroll = (doc.hscroll - 40.0).max(0.0);
                }
                if i.key_pressed(Key::ArrowRight) && !wrap {
                    doc.hscroll = (doc.hscroll + 40.0).min(if hbar { max_h } else { 0.0 });
                }
                copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            });
            let shift = ui.input(|i| i.modifiers.shift);
            let target = match (moved, jump) {
                (_, Some(r)) => Some(r),
                (Some(dr), _) if total > 0 => Some(if has_cur { (cur_row as i64 + dr).clamp(0, total as i64 - 1) as u64 } else { doc.top }),
                _ => None,
            };
            if let Some(tr) = target.and_then(|r| row_line(r).map(|l| (r, l))) {
                let (_, l) = tr;
                doc.sel = Some(match (doc.sel, shift) {
                    (Some((a, _)), true) => (a, l),
                    _ => (l, l),
                });
                doc.part = None;
                doc.reveal = true;
                // Ctrl+End follows the file from there on (like less +F); any other move stops.
                *follow = to_end;
            } else if to_end {
                // Nothing shown yet (empty file, or no match so far): follow what comes.
                *follow = true;
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::A)) && total > 0 {
                if let (Some(a), Some(b)) = (row_line(0), row_line(total - 1)) {
                    doc.sel = Some((a, b));
                    doc.part = None;
                }
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                if let Some((_, c)) = doc.sel {
                    if !doc.expanded.remove(&c) {
                        doc.expanded.insert(c);
                    }
                }
            }
        }
        // Escape takes the focus away before the view runs: it still clears the selection.
        if (focused || resp.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
            doc.sel = None;
            doc.part = None;
        }

        // Row layout: text (with match highlights), level colour, an expanded JSON block.
        struct RowLay {
            line: u64,
            src: Arc<Line>,
            /// Chars of the line before the part that is laid out.
            skip: usize,
            text: Arc<egui::Galley>,
            json: Option<Arc<egui::Galley>>,
            level: Option<Level>,
            dim: bool,
            is_json: bool,
            h: f32,
        }
        let hl = doc.hl.clone();
        let dim_others = !only && filtering;
        let mut lays: HashMap<u64, RowLay> = HashMap::new();
        let layout = |lays: &mut HashMap<u64, RowLay>, doc: &mut Doc, ui: &egui::Ui, r: u64| -> Option<()> {
            if lays.contains_key(&r) {
                return Some(());
            }
            let l = row_line(r)?;
            let line = doc.line(&ix, l);
            let (shown, skip) = shown_text(&line.text, line.cut, hl.as_ref());
            let base = match line.level {
                // Whole lines of small text: more contrast than a dot or a bar needs.
                Some(lv @ (Level::Error | Level::Warn)) => crate::theme::readable_on(lv.color(p), &[p.bg, p.sel], p.fg, 4.5),
                Some(Level::Debug) | Some(Level::Trace) => p.fg2,
                _ => p.fg,
            };
            let dim = dim_others && fo.is_some_and(|o| l < o.done && !o.contains(l));
            // A context line (shown around a match, not a match itself) is a little quieter.
            let context = fo.is_some_and(|o| o.with_context && o.contains(l) && !o.is_hit(l));
            let color = if dim {
                p.fg3.gamma_multiply(0.8)
            } else if context {
                kit::mix(base, p.fg3, 0.55)
            } else {
                base
            };
            let mut job = egui::text::LayoutJob::default();
            let fmt = |c: Color32, bg: Color32| egui::TextFormat { font_id: font.clone(), color: c, background: bg, ..Default::default() };
            // Layer 0: the search matches; then the highlight rules in their order.
            let mut layers: Vec<Vec<(usize, usize)>> = Vec::new();
            if !dim {
                layers.push(hl.as_ref().map(|re| match_ranges(re, &shown)).unwrap_or_default());
                for (re, _) in rules {
                    layers.push(match_ranges(re, &shown));
                }
            }
            if layers.iter().all(|l| l.is_empty()) {
                job.append(&shown, 0.0, fmt(color, Color32::TRANSPARENT));
            } else {
                let tint = if p.dark { 0.42 } else { 0.30 };
                for (s, e, layer) in paint_runs(shown.len(), &layers) {
                    let f = match layer {
                        None => fmt(color, Color32::TRANSPARENT),
                        Some(0) => fmt(Color32::BLACK, Color32::from_rgb(0xff, 0xd6, 0x4a)),
                        Some(k) => fmt(p.fg, rules[k - 1].1.gamma_multiply(tint)),
                    };
                    job.append(&shown[s..e], 0.0, f);
                }
            }
            job.wrap.max_width = if wrap { text_w } else { f32::INFINITY };
            if wrap {
                job.wrap.break_anywhere = true;
            }
            let text = ui.fonts_mut(|f| f.layout_job(job));
            let json = if doc.expanded.contains(&l) {
                line.pretty.as_ref().map(|pj| ui.fonts_mut(|f| f.layout(pj.clone(), font.clone(), p.fg2, text_w - 16.0)))
            } else {
                None
            };
            let h = text.size().y.max(row_h - 4.0) + 4.0 + json.as_ref().map_or(0.0, |g| g.size().y + 14.0);
            lays.insert(r, RowLay { line: l, skip, text, json, level: line.level, dim, is_json: line.pretty.is_some(), h, src: line });
            Some(())
        };

        // The last top row that still fills the view.
        let mut max_top = total;
        let mut acc = 0.0;
        while max_top > 0 {
            if layout(&mut lays, doc, ui, max_top - 1).is_none() {
                break;
            }
            let h = lays[&(max_top - 1)].h;
            if acc + h > rect.height() && max_top < total {
                break;
            }
            acc += h;
            max_top -= 1;
        }
        let view_h = rect.height();
        if doc.top > max_top {
            (doc.top, doc.off) = (max_top, 0.0);
        }
        if wheel_rows != 0 {
            // The user took over: do not jump back when the filter gets there.
            (doc.reveal, doc.anchor) = (false, None);
            if wheel_rows < 0 {
                *follow = false;
            }
            let n = wheel_rows.unsigned_abs();
            if n > 200 {
                doc.top = if wheel_rows < 0 { doc.top.saturating_sub(n) } else { (doc.top + n).min(max_top) };
                doc.off = 0.0;
            } else {
                // How far a row reaches below the view when it starts at its top.
                let over = |lays: &mut HashMap<u64, RowLay>, doc: &mut Doc| {
                    let r = doc.top;
                    layout(lays, doc, ui, r);
                    lays.get(&r).map_or(0.0, |l| (l.h - view_h).max(0.0))
                };
                for _ in 0..n {
                    if wheel_rows > 0 {
                        let room = over(&mut lays, doc);
                        if doc.off < room {
                            doc.off = (doc.off + row_h).min(room);
                        } else if doc.top < max_top {
                            (doc.top, doc.off) = (doc.top + 1, 0.0);
                        }
                    } else if doc.off > 0.0 {
                        doc.off = (doc.off - row_h).max(0.0);
                    } else if doc.top > 0 {
                        doc.top -= 1;
                        doc.off = over(&mut lays, doc);
                    }
                }
            }
        }
        if *follow {
            (doc.top, doc.off) = (max_top, f32::MAX);
            doc.anchor = None;
        }
        // While a new filter is still being run, its rows near the wanted line are not there yet.
        let ready = |l: u64| !rows_only || fo.is_some_and(|o| o.caught_up || o.done > l);
        if let Some(a) = doc.anchor.filter(|a| ready(*a)) {
            doc.anchor = None;
            (doc.top, doc.off) = (line_row(a), 0.0);
        }
        if doc.reveal && doc.sel.is_none_or(|s| ready(s.1)) {
            doc.reveal = false;
            if let Some((_, c)) = doc.sel {
                let r = line_row(c);
                if r < doc.top || r >= doc.top + doc.shown.max(1) {
                    doc.off = 0.0;
                    doc.top = if r < doc.top { r } else { r.saturating_sub(doc.shown.max(1) / 2) };
                    if r >= doc.top + vis {
                        doc.top = r.saturating_sub(vis / 2);
                    }
                }
            }
        }
        doc.top = doc.top.min(max_top);
        // Only a row taller than the view starts above it.
        let top = doc.top;
        layout(&mut lays, doc, ui, top);
        doc.off = doc.off.min(lays.get(&top).map_or(0.0, |l| (l.h - view_h).max(0.0)));
        // A match past the right edge comes into view too.
        let mut to_x = None;
        if doc.reveal_x && !doc.reveal {
            doc.reveal_x = false;
            to_x = doc.sel.map(|s| line_row(s.1));
        } else if doc.first_x && doc.anchor.is_none() && fo.is_some_and(|o| o.caught_up || o.rows() > 0) {
            doc.first_x = false;
            to_x = Some(top).filter(|r| lays.get(r).is_some_and(|l| l.skip > 0));
        }
        if !wrap {
            if let Some(r) = to_x {
                layout(&mut lays, doc, ui, r);
                if let (Some(lay), Some(re)) = (lays.get(&r), hl.as_ref()) {
                    let text = lay.text.text();
                    if let Some(m) = re.find(text) {
                        let at = |b: usize| lay.text.pos_from_cursor(egui::text::CCursor::new(text[..b].chars().count())).left();
                        doc.hscroll = scroll_to_span(doc.hscroll, text_w, at(m.start()), at(m.end()));
                        // The bar may not be up yet: the next frame keeps this position.
                        doc.max_w = doc.max_w.max(lay.text.size().x);
                        ctx.request_repaint();
                    }
                }
            }
        }

        // Draw.
        let painter = ui.painter_at(rect);
        let sel = doc.sel.map(|(a, b)| (a.min(b), a.max(b)));
        let mut hits: Vec<(f32, f32, u64, u64)> = Vec::new();
        let mut toggles: Vec<(egui::Rect, u64)> = Vec::new();
        let mut mark_hits: Vec<(egui::Rect, u64)> = Vec::new();
        let mut y = rect.top() - doc.off;
        let mut r = doc.top;
        let mut fully = 0;
        let mut max_w: f32 = 0.0;
        let hscroll = if wrap { 0.0 } else { doc.hscroll };
        let part = doc.part();
        // No empty column of line numbers beside "nothing here".
        if total > 0 {
            painter.rect_filled(egui::Rect::from_min_max(rect.min, egui::pos2(rect.left() + gutter, rect.bottom())), 0.0, p.bg2);
        }
        // With context lines, a dashed line parts groups that are not next to each other (grep's "--").
        let groups = rows_only && fo.is_some_and(|o| o.with_context);
        while r < total && y < rect.bottom() {
            if layout(&mut lays, doc, ui, r).is_none() {
                break;
            }
            let lay = &lays[&r];
            let row = egui::Rect::from_min_size(egui::pos2(rect.left(), y), egui::vec2(rect.width() - bar_w, lay.h));
            if part.is_none() && sel.is_some_and(|(a, b)| (a..=b).contains(&lay.line)) {
                painter.rect_filled(row, 0.0, p.sel);
            } else if !lay.dim {
                match lay.level {
                    Some(Level::Error) => {
                        painter.rect_filled(row, 0.0, kit::RED.gamma_multiply(if p.dark { 0.10 } else { 0.06 }));
                    }
                    Some(Level::Warn) => {
                        painter.rect_filled(row, 0.0, AMBER.gamma_multiply(if p.dark { 0.08 } else { 0.06 }));
                    }
                    _ => {}
                }
            }
            if groups && r > 0 && row_line(r - 1).is_some_and(|prev| prev + 1 != lay.line) {
                let sep = Stroke::new(1.0, crate::theme::border2(p));
                painter.extend(egui::Shape::dashed_line(&[egui::pos2(rect.left() + gutter, y), egui::pos2(rect.right() - bar_w, y)], sep, 6.0, 4.0));
            }
            if let Some(lv) = lay.level {
                painter.rect_filled(egui::Rect::from_min_size(egui::pos2(rect.left() + 3.0, y + 2.0), egui::vec2(3.0, lay.h - 4.0)), 1.5, lv.color(p));
            }
            // The bookmark dot; a click in that strip toggles it.
            let dot = egui::pos2(rect.left() + 14.0, y + row_h / 2.0);
            if doc.marks.contains(&lay.line) {
                painter.circle_filled(dot, 4.0, p.accent);
            }
            mark_hits.push((egui::Rect::from_center_size(dot, Vec2::new(12.0, row_h)), lay.line));
            let num_color = if sel.is_some_and(|(_, _)| doc.sel.is_some_and(|s| s.1 == lay.line)) { p.accent } else { p.fg3 };
            painter.text(egui::pos2(rect.left() + gutter - 22.0, y + row_h / 2.0), egui::Align2::RIGHT_CENTER, (lay.line + 1).to_string(), font.clone(), num_color);
            if lay.is_json {
                let tr = egui::Rect::from_center_size(egui::pos2(rect.left() + gutter - 10.0, y + row_h / 2.0), Vec2::splat(16.0));
                let open = lay.json.is_some();
                crate::icons::paint(ui, tr, if open { "chevron-down" } else { "chevron-right" }, 12.0, if open { p.accent } else { p.fg3 });
                toggles.push((tr.expand(2.0), lay.line));
            }
            let tx = text_x - hscroll;
            max_w = max_w.max(lay.text.size().x);
            let text_clip = painter.with_clip_rect(egui::Rect::from_min_max(egui::pos2(rect.left() + gutter + 2.0, rect.top()), egui::pos2(rect.right() - bar_w, rect.bottom())));
            // The text selected inside the line, over each of its wrapped rows.
            if let Some((_, a, b)) = part.filter(|x| x.0 == lay.line) {
                let (a, b) = (raw_to_shown(&lay.src.text, lay.skip, a), raw_to_shown(&lay.src.text, lay.skip, b));
                let mut at = 0;
                for gr in &lay.text.rows {
                    let n = gr.char_count_excluding_newline().0;
                    let (s, e) = (a.max(at), b.min(at + n));
                    if s < e {
                        let x = |c: usize| tx + gr.pos.x + gr.x_offset(egui::text::CharIndex(c - at));
                        let sel_r = egui::Rect::from_min_max(egui::pos2(x(s), y + 2.0 + gr.min_y()), egui::pos2(x(e), y + 2.0 + gr.max_y()));
                        text_clip.rect_filled(sel_r, 2.0, p.accent.gamma_multiply(if p.dark { 0.5 } else { 0.3 }));
                    }
                    at += gr.char_count_including_newline().0;
                }
            }
            text_clip.galley(egui::pos2(tx, y + 2.0), lay.text.clone(), p.fg);
            if let Some(g) = &lay.json {
                let top = y + lay.text.size().y.max(row_h - 4.0) + 6.0;
                let box_r = egui::Rect::from_min_size(egui::pos2(text_x, top), egui::vec2(text_w, g.size().y + 8.0));
                text_clip.rect(box_r, 6.0, p.bg2, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                text_clip.galley(egui::pos2(text_x + 8.0, top + 4.0), g.clone(), p.fg2);
            }
            hits.push((y, y + lay.h, r, lay.line));
            y += lay.h;
            if y <= rect.bottom() {
                fully += 1;
            }
            r += 1;
        }
        doc.max_w = doc.max_w.max(max_w);
        doc.shown = fully.max(1);
        doc.sel_seen = doc.sel.is_some_and(|(_, c)| hits.iter().any(|h| h.3 == c));
        if doc.anchor.is_none() && !doc.reveal {
            doc.top_line = row_line(doc.top).unwrap_or(0);
        }
        if total > 0 {
            painter.vline(rect.left() + gutter, rect.y_range(), Stroke::new(1.0, p.border));
        }

        if total == 0 && rows_only && fo.is_some_and(|o| o.caught_up) {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(((rect.height() - 60.0) / 2.0).max(6.0));
                    ui.label(RichText::new(t("Không có dòng nào khớp bộ lọc")).color(p.fg2));
                    ui.add_space(6.0);
                    clear_filter = kit::btn(ui, p, "x", t("Bỏ mọi bộ lọc")).clicked();
                });
            });
        } else if total == 0 {
            let msg = if let Some(e) = fo.and_then(|o| o.error.as_ref()).filter(|_| rows_only) {
                tf(format!("Không đọc được file: {e}"))
            } else if rows_only || ix.indexing {
                t("Đang đọc…").to_string()
            } else {
                t("File trống").to_string()
            };
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, msg, FontId::proportional(13.0), p.fg3);
        }

        // Clicks: JSON toggles, selection (Shift extends, dragging selects a range).
        let line_at = |py: f32| -> Option<u64> { hits.iter().find(|h| py >= h.0 && py < h.1).map(|h| h.3).or_else(|| if py >= y { hits.last().map(|h| h.3) } else { hits.first().map(|h| h.3) }) };
        let pointer = ui.input(|i| i.pointer.interact_pos());
        // The char of the line under a place in its text (None: on the line numbers, or in the open
        // JSON when `strict`).
        let char_at = |pos: egui::Pos2, strict: bool| -> Option<usize> {
            let (y0, _, r, _) = hits.iter().find(|h| pos.y >= h.0 && pos.y < h.1)?;
            let lay = lays.get(r)?;
            let at = pos - egui::pos2(text_x - hscroll, y0 + 2.0);
            if pos.x < rect.left() + gutter || (strict && at.y > lay.text.size().y + 2.0) {
                return None;
            }
            Some(shown_to_raw(&lay.src.text, lay.skip, lay.text.cursor_from_pos(at).index.0))
        };
        // The word under a place in the text.
        let word_at = |pos: egui::Pos2| -> Option<(u64, usize, usize)> {
            let c = char_at(pos, true)?;
            let (_, _, r, l) = hits.iter().find(|h| pos.y >= h.0 && pos.y < h.1)?;
            word_span(&lays.get(r)?.src.text, c).map(|(a, b)| (*l, a, b))
        };
        if resp.hovered() && ui.input(|i| i.pointer.hover_pos()).is_some_and(|pos| char_at(pos, true).is_some()) {
            ctx.set_cursor_icon(egui::CursorIcon::Text);
        }
        if resp.clicked() {
            if let Some(pos) = pointer {
                if let Some((_, l)) = toggles.iter().find(|(tr, _)| tr.contains(pos)) {
                    if !doc.expanded.remove(l) {
                        doc.expanded.insert(*l);
                    }
                } else if let Some((_, l)) = mark_hits.iter().find(|(mr, _)| mr.contains(pos)) {
                    mark_toggle = Some(*l);
                } else if let Some(l) = line_at(pos.y) {
                    let shift = ui.input(|i| i.modifiers.shift);
                    doc.sel = Some(match (doc.sel, shift) {
                        (Some((a, _)), true) => (a, l),
                        _ => (l, l),
                    });
                    doc.part = None;
                }
            }
        }
        if resp.double_clicked() {
            // A word, as in any editor (the arrow and Enter open the JSON).
            if let Some(w) = pointer.and_then(word_at) {
                doc.sel = Some((w.0, w.0));
                doc.part = Some(w);
            }
        }
        if resp.drag_started() {
            // From where the button went down: the drag is only seen some pixels later.
            if let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(pointer) {
                if let Some(l) = line_at(pos.y) {
                    doc.sel = Some((l, l));
                    doc.part = None;
                    doc.drag = Some((l, char_at(pos, true)));
                }
            }
        }
        if resp.dragged() {
            if let Some(pos) = pointer {
                if pos.y < rect.top() {
                    (doc.top, doc.off) = (doc.top.saturating_sub(1), 0.0);
                    *follow = false;
                } else if pos.y > rect.bottom() {
                    doc.top = (doc.top + 1).min(max_top);
                }
                if let (Some(l), Some((a, from))) = (line_at(pos.y), doc.drag) {
                    doc.sel = Some((a, l));
                    // Inside one line the drag takes text; over several, whole lines.
                    doc.part = None;
                    if let Some(from) = from.filter(|_| l == a) {
                        let x = pos.x.max(rect.left() + gutter);
                        let to = char_at(egui::pos2(x, pos.y), false).unwrap_or(from);
                        doc.part = Some((l, from, to));
                        // Past a side of the view: the line moves under the pointer.
                        if hbar && pos.x > rect.right() - bar_w {
                            doc.hscroll = (doc.hscroll + 12.0).min(max_h);
                        } else if hbar && pos.x < text_x {
                            doc.hscroll = (doc.hscroll - 12.0).max(0.0);
                        }
                    }
                }
                ctx.request_repaint();
            }
        }
        if resp.secondary_clicked() {
            if let Some(l) = pointer.and_then(|pos| line_at(pos.y)) {
                if !sel.is_some_and(|(a, b)| (a..=b).contains(&l)) {
                    doc.sel = Some((l, l));
                }
            }
            // On one line with no text selected: the menu offers the word under the pointer.
            if doc.part().is_none() {
                if let Some(w) = pointer.and_then(word_at).filter(|w| doc.sel == Some((w.0, w.0))) {
                    doc.part = Some(w);
                }
            }
        }
        let part_text = doc.part().map(|(l, a, b)| char_slice(&doc.line(&ix, l).text, a, b));
        let mut menu_copy = false;
        let mut menu_text = false;
        let mut act: Option<TextAct> = None;
        let mut menu_json = None;
        let mut show_all = false;
        let mut set_bound: Option<(bool, String)> = None;
        resp.context_menu(|ui| {
            if let Some(text) = &part_text {
                let short = if text.chars().count() > 32 { format!("{}…", char_slice(text, 0, 31)) } else { text.clone() };
                if ui.button(tf(format!("Sao chép “{short}”"))).clicked() {
                    menu_text = true;
                    ui.close();
                }
                for (a, label) in [(TextAct::Filter, tf(format!("Lọc theo “{short}”"))), (TextAct::Exclude, tf(format!("Loại trừ “{short}”"))), (TextAct::Color, tf(format!("Tô màu “{short}”")))] {
                    if ui.button(label).clicked() {
                        act = Some(a);
                        ui.close();
                    }
                }
                ui.separator();
            }
            if ui.button(t("Sao chép dòng đã chọn")).clicked() {
                menu_copy = true;
                ui.close();
            }
            if let Some((_, c)) = doc.sel {
                let label = if doc.marks.contains(&c) { t("Bỏ dấu trang (Ctrl+F2)") } else { t("Đánh dấu dòng (Ctrl+F2)") };
                if ui.button(label).clicked() {
                    mark_toggle = Some(c);
                    ui.close();
                }
            }
            if let Some((_, c)) = doc.sel {
                // Read (not only looked up in the cache): the last line is never cached.
                let line = doc.line(&ix, c);
                let pretty = line.pretty.clone();
                if pretty.is_some() && ui.button(t("Sao chép JSON đã định dạng")).clicked() {
                    menu_json = pretty;
                    ui.close();
                }
                if rows_only {
                    ui.separator();
                    if ui.button(t("Xem dòng này trong toàn bộ file")).on_hover_text(t("Chuyển sang chế độ Tô sáng: thấy cả các dòng quanh nó, bộ lọc vẫn giữ")).clicked() {
                        show_all = true;
                        ui.close();
                    }
                }
                if let Some(b) = line_bound(&line.text) {
                    ui.separator();
                    if ui.button(tf(format!("Lọc từ thời điểm {b}"))).clicked() {
                        set_bound = Some((false, b.clone()));
                        ui.close();
                    }
                    if ui.button(tf(format!("Lọc đến thời điểm {b}"))).clicked() {
                        set_bound = Some((true, b));
                        ui.close();
                    }
                }
            }
        });
        if show_all {
            doc.reveal = true;
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if let Some(j) = menu_json {
            ctx.copy_text(j);
            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép JSON"));
        }

        // Scroll bar.
        if total > 0 {
            let track = egui::Rect::from_min_max(egui::pos2(rect.right() - bar_w, rect.top()), rect.right_bottom());
            let sresp = ui.interact(track, id.with("bar"), Sense::click_and_drag());
            let span = max_top.max(1) as f32;
            let th = if max_top == 0 { track.height() } else { thumb_len(track.height(), vis as f32 / total as f32) };
            let ty = track.top() + (track.height() - th) * (doc.top as f32 / span).min(1.0);
            if (sresp.dragged() || sresp.clicked()) && max_top > 0 {
                if let Some(pos) = pointer {
                    let f = ((pos.y - track.top() - th / 2.0) / (track.height() - th).max(1.0)).clamp(0.0, 1.0);
                    (doc.top, doc.off) = ((f as f64 * max_top as f64).round() as u64, 0.0);
                    (doc.reveal, doc.anchor) = (false, None);
                    *follow = doc.top >= max_top && *follow;
                    if doc.top < max_top {
                        *follow = false;
                    }
                }
            }
            let hov = sresp.hovered() || sresp.dragged();
            painter.rect_filled(track, 0.0, p.bg2);
            painter.rect_filled(egui::Rect::from_min_size(egui::pos2(track.left() + 2.0, ty), egui::vec2(bar_w - 4.0, th)), 3.0, if hov { p.fg3 } else { kit::mix(p.fg3, p.bg2, 0.45) });
            // In the highlight mode: where the matches are in the file (one look per 2 px, so any
            // number of them costs the same).
            if let Some(o) = fo.filter(|_| filtering && !rows_only) {
                let all = o.hit_lines();
                let n = (track.height() / 2.0) as u64;
                for k in 0..n {
                    let (a, b) = (k as u128 * total as u128 / n as u128, (k + 1) as u128 * total as u128 / n as u128);
                    let i = all.partition_point(|&l| (l as u128) < a);
                    if all.get(i).is_some_and(|&l| (l as u128) < b.max(a + 1)) {
                        painter.rect_filled(egui::Rect::from_min_size(egui::pos2(track.right() - 5.0, track.top() + k as f32 * 2.0), egui::vec2(5.0, 2.0)), 0.0, AMBER);
                    }
                }
            }
            // Where the bookmarks are in the file.
            for &l in doc.marks.iter().take(MAX_MARKS) {
                let my = track.top() + track.height() * (line_row(l) as f32 / total as f32).min(1.0);
                painter.hline(track.x_range(), my, Stroke::new(2.0, p.accent));
            }
        }
        if hbar {
            let strip = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom()), outer.right_bottom());
            let track = egui::Rect::from_min_max(egui::pos2(rect.left() + gutter, rect.bottom()), egui::pos2(rect.right() - bar_w, outer.bottom()));
            let hresp = ui.interact(track, id.with("hbar"), Sense::click_and_drag());
            let tw = thumb_len(track.width(), text_w / (text_w + max_h));
            if let Some(pos) = pointer.filter(|_| hresp.dragged() || hresp.clicked()) {
                doc.hscroll = ((pos.x - track.left() - tw / 2.0) / (track.width() - tw).max(1.0)).clamp(0.0, 1.0) * max_h;
            }
            let x = track.left() + (track.width() - tw) * (doc.hscroll / max_h.max(1.0)).min(1.0);
            let hov = hresp.hovered() || hresp.dragged();
            ui.painter().rect_filled(strip, 0.0, p.bg2);
            ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(x, track.top() + 2.0), egui::vec2(tw, bar_w - 4.0)), 3.0, if hov { p.fg3 } else { kit::mix(p.fg3, p.bg2, 0.45) });
        }
        // New lines below while not following: a pill that jumps there and follows again.
        let now_lines = ix.lines();
        let base = match doc.base_lines {
            _ if *follow => Some(now_lines),
            None if !ix.indexing => Some(now_lines),
            Some(b) => Some(b.min(now_lines)),
            None => None,
        };
        doc.base_lines = base;
        // Showing only the matches: count the new matching rows, not every new line.
        let fresh = match (rows_only, base) {
            (true, Some(b)) if b < now_lines => fo.map_or(0, |o| o.rows_from(b)),
            (true, _) => 0,
            (false, _) => new_lines(base, now_lines),
        };
        if fresh > 0 {
            let label = if rows_only { tf(format!("{} dòng khớp mới", fmt_count(fresh))) } else { tf(format!("{} dòng mới", fmt_count(fresh))) };
            let font = FontId::proportional(12.5);
            let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), p.fg).size().x);
            let pill = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.bottom() - 26.0), Vec2::new(tw + 40.0, 30.0));
            let presp = ui.interact(pill, id.with("new-lines"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let (h, _) = kit::anim(ui, &presp);
            painter.rect(pill, 15.0, kit::mix(p.bg2, p.bg3, h), Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(pill.left() + 16.0, pill.center().y), Vec2::splat(14.0)), "arrow-down", 14.0, p.accent);
            painter.text(egui::pos2(pill.left() + 28.0, pill.center().y), egui::Align2::LEFT_CENTER, label, font, p.fg);
            if presp.on_hover_text(t("Tới cuối file và theo dõi tiếp (Ctrl+End)")).clicked() {
                *follow = true;
                doc.base_lines = Some(now_lines);
                ctx.request_repaint();
            }
        }
        drop(guard);
        drop(ix);

        let copy = copy || (focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::C)));
        if let Some(text) = part_text.as_ref().filter(|_| menu_text || (copy && !menu_copy)) {
            ctx.copy_text(text.clone());
            kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {} ký tự", fmt_count(text.chars().count() as u64))));
        } else if copy || menu_copy {
            match doc.selected(rows_only) {
                Some(job) if job.small() => finish_copy(&ctx, job.run()),
                Some(job) => {
                    // Many lines, maybe on a slow drive: read beside the page, which takes the text
                    // from the slot. A newer copy replaces the slot.
                    let slot = Arc::new(Mutex::new(None));
                    let (s2, c2) = (slot.clone(), ctx.clone());
                    let _ = std::thread::Builder::new().name("logview-copy".into()).spawn(move || {
                        let r = job.run();
                        *s2.lock().unwrap() = Some(r);
                        c2.request_repaint();
                    });
                    self.copying = Some(slot);
                    kit::toast(&ctx, kit::Kind::Info, t("Đang sao chép…"));
                }
                None => kit::toast(&ctx, kit::Kind::Info, t("Chưa chọn dòng nào")),
            }
        }
        if let Some(l) = mark_toggle {
            if !doc.marks.remove(&l) {
                if doc.marks.len() < MAX_MARKS {
                    doc.marks.insert(l);
                } else {
                    kit::toast(&ctx, kit::Kind::Error, tf(format!("Tối đa {MAX_MARKS} dấu trang mỗi file")));
                }
            }
            self.save_marks();
        }
        if show_all {
            self.highlight = true;
            self.follow = false;
            self.save();
        }
        if clear_filter {
            self.spec = FilterSpec { context: self.spec.context, regex: self.spec.regex, case: self.spec.case, ..Default::default() };
            self.time_from.clear();
            self.time_to.clear();
        }
        if let (Some(a), Some(text)) = (act, &part_text) {
            self.text_act(a, text, &ctx);
        }
        match set_bound {
            Some((false, b)) => self.time_from = b,
            Some((true, b)) => self.time_to = b,
            None => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Exports `ranges` of the file `src`.
    fn export_lines(src: &Path, enc: Enc, ranges: &[(u64, u64)], dest: &Path, cancel: &AtomicBool) -> std::io::Result<usize> {
        export_rows(&mut File::open(src)?, &FileSig::default(), enc, &Rows::Ranges(ranges.to_vec()), dest, cancel)
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The signature of a file indexed to its end.
    fn sig_of(path: &Path) -> FileSig {
        let b = std::fs::read(path).unwrap();
        let mut sig = FileSig { head: trim_nul(&b[..b.len().min(4096)]).to_vec(), ..Default::default() };
        sig.feed(0, &b);
        sig
    }

    #[test]
    fn a_scroll_handle_fits_a_track_of_any_height() {
        assert_eq!(thumb_len(100.0, 0.5), 50.0);
        assert_eq!(thumb_len(100.0, 0.01), 24.0);
        assert_eq!(thumb_len(10.0, 0.01), 10.0);
        assert_eq!(thumb_len(0.0, 0.5), 0.0);
        assert_eq!(thumb_len(-5.0, 0.5), 0.0);
    }

    #[test]
    fn a_signature_tells_growth_from_another_file() {
        let dir = test_dir("sig");
        let path = dir.join("a.log");
        let banner = "=".repeat(5000);
        std::fs::write(&path, format!("{banner}\nrun 1 a\n")).unwrap();
        let sig = sig_of(&path);
        assert_eq!((sig.tail.len(), sig.end), (256, 5009));
        let holds = |s: &FileSig| s.holds(&mut File::open(&path).unwrap()).unwrap();
        std::fs::write(&path, format!("{banner}\nrun 1 a\nmore\n")).unwrap();
        assert!(holds(&sig), "it grew");
        std::fs::write(&path, format!("{banner}\nrun 2 b\nmore\n")).unwrap();
        assert!(!holds(&sig), "same first 4 KB, other lines");
        std::fs::write(&path, "x").unwrap();
        assert!(!holds(&sig), "cut");
        // Bytes fed in pieces are joined; a gap (NUL padding) starts again after it.
        let mut s = FileSig::default();
        s.feed(0, b"ab");
        s.feed(2, b"cd\0\0");
        assert_eq!((s.tail.as_slice(), s.end), (&b"abcd"[..], 4));
        s.feed(6, b"\0\0");
        assert_eq!(s.end, 4);
        s.feed(8, b"ef");
        assert_eq!((s.tail.as_slice(), s.end), (&b"ef"[..], 10));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_restarted_log_with_the_same_banner_is_a_new_file() {
        let dir = test_dir("banner");
        let path = dir.join("app.log");
        let banner = "#".repeat(300);
        std::fs::write(&path, format!("{banner}\nfirst\n")).unwrap();
        let sh = Arc::new(Shared::new(false));
        let (p2, s2) = (path.clone(), sh.clone());
        let th = std::thread::spawn(move || index_worker(p2, s2, egui::Context::default()));
        let wait = |f: &dyn Fn(&Index) -> bool| {
            (0..200).any(|_| {
                let ok = f(&sh.index.read().unwrap());
                if !ok {
                    std::thread::sleep(Duration::from_millis(50));
                }
                ok
            })
        };
        let one = wait(&|ix| ix.lines() == 2 && !ix.indexing);
        let g = sh.index.read().unwrap().generation;
        // Longer than before, in one write over the old bytes: the size never shrinks.
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.write_all(format!("{banner}\na\nb\nc\nd\ne\nf\n").as_bytes()).unwrap();
        }
        let two = wait(&|ix| ix.generation > g && ix.lines() == 7 && !ix.indexing);
        sh.stop.store(true, Ordering::Relaxed);
        th.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(one && two);
    }

    #[test]
    fn a_dead_handle_is_opened_again_and_a_failed_line_says_so() {
        let dir = test_dir("reopen");
        let (path, other) = (dir.join("a.log"), dir.join("empty"));
        std::fs::write(&path, "one\ntwo\n").unwrap();
        std::fs::write(&other, "").unwrap();
        let mut d = Doc::open(path.clone(), &egui::Context::default(), BTreeSet::new());
        let ix = Index { starts: vec![0, 4, 8], scanned: 8, len: 8, generation: 1, indexing: false, ..Default::default() };
        assert_eq!(d.line(&ix, 0).text, "one");
        // A handle that gives nothing any more, while the file is fine.
        d.file = Some(File::open(&other).unwrap());
        assert_eq!(d.line(&ix, 1).text, "two");
        d.cache.clear();
        std::fs::write(&path, "").unwrap();
        let bad = unread_line().text.clone();
        assert_eq!(d.line(&ix, 1).text, bad);
        std::fs::write(&path, "one\ntwo\n").unwrap();
        d.read_failed = Some(Instant::now());
        assert_eq!(d.line(&ix, 1).text, bad, "not tried on every frame");
        d.read_failed = None;
        assert_eq!(d.line(&ix, 1).text, "two");
        drop(d);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_worker_about_to_park_is_not_missed() {
        let sh = Shared::new(true);
        // The flag is up although the page does not look hidden: the frame still wakes and clears it.
        sh.parked.store(true, Ordering::SeqCst);
        sh.threads.lock().unwrap().push(std::thread::current());
        sh.mark_seen();
        assert!(!sh.parked.load(Ordering::SeqCst));
        // Its wake-up is kept for the park that comes after it.
        let t0 = Instant::now();
        std::thread::park_timeout(Duration::from_secs(20));
        assert!(t0.elapsed() < Duration::from_secs(10));
        assert!(SHOWN_TICK < HIDDEN_AFTER && READ_RETRY < SHOWN_TICK);
    }

    #[test]
    fn an_export_of_a_replaced_log_fails() {
        let dir = test_dir("rotated");
        let (path, dest) = (dir.join("a.log"), dir.join("out.log"));
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let sig = sig_of(&path);
        let go = AtomicBool::new(false);
        let sh = Arc::new(Shared::new(false));
        *sh.index.write().unwrap() = Index { starts: vec![0, 4, 8], scanned: 8, len: 8, generation: 1, indexing: false, ..Default::default() };
        let all = Rows::All { sh: sh.clone(), generation: 1, lines: 2, end: 8 };
        let some = Rows::Ranges(vec![(4, 8)]);
        let mut f = File::open(&path).unwrap();
        assert_eq!(export_rows(&mut f, &sig, Enc::Utf8, &all, &dest, &go).unwrap(), 2);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "one\ntwo\n");
        // Overwritten in place (copytruncate), and longer than before.
        std::fs::write(&path, "uno\ndos\ntres\n").unwrap();
        assert!(export_rows(&mut f, &sig, Enc::Utf8, &some, &dest, &go).is_err());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "one\ntwo\n", "the old export stays");
        // The index went on to another file: its line starts are not this one's.
        let sig = sig_of(&path);
        sh.index.write().unwrap().generation = 2;
        assert!(export_rows(&mut f, &sig, Enc::Utf8, &all, &dest, &go).is_err());
        assert_eq!(export_rows(&mut f, &sig, Enc::Utf8, &some, &dest, &go).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "dos\n");
        drop(f);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_export_takes_its_lines_from_the_index_in_batches() {
        let dir = test_dir("batches");
        let (path, dest) = (dir.join("a.log"), dir.join("out.log"));
        let n = EXPORT_ROWS * 2 + 5;
        let text = "ab\n".repeat(n);
        std::fs::write(&path, format!("{text}later\n")).unwrap();
        let sh = Arc::new(Shared::new(false));
        // A line came after the export was asked for: it is left out.
        let starts = (0..=n as u64).map(|i| i * 3).chain([n as u64 * 3 + 6]).collect();
        *sh.index.write().unwrap() = Index { starts, scanned: n as u64 * 3 + 6, generation: 1, ..Default::default() };
        let rows = Rows::All { sh, generation: 1, lines: n as u64, end: n as u64 * 3 };
        assert_eq!(export_rows(&mut File::open(&path).unwrap(), &FileSig::default(), Enc::Utf8, &rows, &dest, &AtomicBool::new(false)).unwrap(), n);
        assert!(std::fs::read_to_string(&dest).unwrap() == text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_reads_near_and_far_lines() {
        let dir = test_dir("copy");
        let path = dir.join("a.log");
        let far = "x".repeat(COPY_GAP as usize + 1);
        let long = "y".repeat(MAX_LINE_READ as usize + 3);
        std::fs::write(&path, format!("one\r\ntwo\n{far}\nthree\n{long}\nend")).unwrap();
        let a = 9 + far.len() as u64 + 1;
        let b = a + 6 + long.len() as u64 + 1;
        let mut f = File::open(&path).unwrap();
        assert_eq!(copy_ranges(&mut f, Enc::Utf8, &[(0, 5), (5, 9), (a, a + 6)]).unwrap(), ("one\ntwo\nthree".to_string(), 3, false));
        let (text, n, cut) = copy_ranges(&mut f, Enc::Utf8, &[(a, a + 6), (a + 6, b), (b, b + 3)]).unwrap();
        assert!(cut && n == 3 && text == format!("three\n{}\nend", &long[..MAX_LINE_READ as usize]));
        assert!(copy_ranges(&mut f, Enc::Utf8, &[(b, b + 9)]).is_err(), "past the end");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_lines_are_counted_and_read_whole_enough() {
        let dir = test_dir("long");
        let path = dir.join("a.log");
        // The level is lost and the time not seen when a JSON line is cut at 4 KB.
        let json = format!("{{\"level\":50,\"msg\":\"{}\",\"time\":1714550400000}}", "m".repeat(5000));
        let long = "z".repeat(MAX_LINE_READ as usize + 1);
        std::fs::write(&path, format!("{json}\n{long}\n")).unwrap();
        let (a, b) = (json.len() as u64 + 1, (json.len() + long.len()) as u64 + 2);
        let sh = Arc::new(Shared::new(false));
        *sh.index.write().unwrap() = Index { starts: vec![0, a, b], scanned: b, len: b, generation: 1, indexing: false, ..Default::default() };
        let cancel = Arc::new(AtomicBool::new(false));
        let (out, hist) = (Arc::new(Mutex::new(FilterOut::default())), Arc::new(Mutex::new(HistOut::default())));
        let m = Matcher::new(&FilterSpec { query: "needle".into(), ..Default::default() }).unwrap();
        let (p, s, c, o) = (path.clone(), sh.clone(), cancel.clone(), out.clone());
        let t1 = std::thread::spawn(move || filter_worker(p, s, m, c, o, egui::Context::default()));
        let (p, s, c, o) = (path.clone(), sh.clone(), cancel.clone(), hist.clone());
        let t2 = std::thread::spawn(move || hist_worker(p, s, c, o, egui::Context::default()));
        let done = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            out.lock().unwrap().caught_up && hist.lock().unwrap().caught_up
        });
        cancel.store(true, Ordering::Relaxed);
        t1.join().unwrap();
        t2.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(done);
        assert_eq!(out.lock().unwrap().long, 1);
        let h = &hist.lock().unwrap().hist;
        // Both lines: the second takes the level and the time of the first.
        assert_eq!(h.buckets.iter().map(|(k, c)| (*k, c[0])).collect::<Vec<_>>(), vec![(epoch_ts(1_714_550_400_000).unwrap().key() / 1000, 2)]);
    }

    #[test]
    fn odd_stamps_do_not_stretch_the_histogram() {
        let d = day(2024, 5, 1);
        let mut h = Hist::default();
        h.add(Ts { day: None, ms: 36_000_000 }, None);
        h.add(Ts { day: d, ms: 0 }, None);
        h.add(Ts { day: None, ms: 5 }, None);
        assert_eq!((h.no_ts, h.buckets.len(), h.dated), (2, 1, true));
        let mut undated = Hist::default();
        undated.add(Ts { day: None, ms: 7 }, Some(Level::Info));
        let dated = h.clone();
        h.merge(undated.clone());
        assert_eq!((h.no_ts, h.buckets.len()), (3, 1));
        undated.merge(dated);
        assert_eq!((undated.no_ts, undated.buckets.len(), undated.dated), (3, 1, true));
        // Placeholder dates in the text are not the line's stamp.
        assert!(log_day(day(1970, 1, 1).unwrap()) && !log_day(day(1969, 12, 31).unwrap()));
        assert!(log_day(day(2199, 12, 31).unwrap()) && !log_day(day(2200, 1, 1).unwrap()));
        assert_eq!(parse_ts("  expires=0001-01-01T00:00:00Z"), None);
        assert_eq!(parse_ts("  expires=9999-12-31 23:59:59"), None);
        assert_eq!(parse_ts("[01/Jan/0001:00:00:00 +0000]"), None);
        assert_eq!(parse_ts(r#"{"time":"0001-01-01T00:00:00Z","ts":1714550400}"#), epoch_ts(1_714_550_400_000));
        assert_eq!(parse_ts("until 0001-01-01 00:00:00, at 2024-05-01 00:00:05"), Some(Ts { day: d, ms: 5000 }));
    }

    #[test]
    fn ansi_sequences_are_dropped() {
        assert_eq!(strip_ansi("\x1b[32mINFO\x1b[0m đã chạy"), "INFO đã chạy");
        assert_eq!(strip_ansi("a\x1b[1;38;5;208mb\x1b[Kc"), "abc");
        assert_eq!(strip_ansi("\x1b]0;title\x07x \x1b]8;;http://a.b\x1b\\link\x1b]8;;\x1b\\!"), "x link!");
        assert_eq!(strip_ansi("\x1b(Bq\x1b="), "q");
        // Cut short at the end, or before a character outside the sequences.
        assert_eq!(strip_ansi("x\x1b[3"), "x");
        assert_eq!(strip_ansi("x\x1b"), "x");
        assert_eq!(strip_ansi("\x1bạ"), "ạ");
        // The level is found in a coloured line.
        assert_eq!(decode(b"\x1b[31mERROR\x1b[0m no\r\n", Enc::Utf8), "ERROR no");
        assert_eq!(detect_level(&decode(b"\x1b[31mERROR\x1b[0m no\n", Enc::Utf8)), Some(Level::Error));
    }

    #[test]
    fn toolbar_groups_wrap_whole() {
        assert!(!group_fits(None, 1000.0, 19.0));
        assert!(group_fits(Some(100.0), 119.0, 19.0));
        assert!(!group_fits(Some(100.0), 118.0, 19.0));
        assert!(!group_fits(Some(f32::MAX), 4000.0, 19.0));
    }

    #[test]
    fn sideways_scroll_shows_the_match() {
        assert_eq!(scroll_to_span(50.0, 100.0, 60.0, 140.0), 50.0);
        assert_eq!(scroll_to_span(50.0, 100.0, 10.0, 30.0), 0.0);
        assert!((scroll_to_span(0.0, 100.0, 400.0, 420.0) - 370.0).abs() < 0.01);
    }

    #[test]
    fn rows_and_match_number_in_a_filter() {
        let o = FilterOut { matches: vec![2, 3, 7, 9], hits: vec![3, 9], with_context: true, tail: Some(12), tail_hit: true, ..Default::default() };
        assert_eq!(o.rows_between(3, 9), 3);
        assert_eq!(o.rows_between(4, 6), 0);
        assert_eq!(o.rows_between(0, u64::MAX), 5);
        assert_eq!((o.hit_no(3), o.hit_no(9), o.hit_no(12), o.hit_no(7)), (Some(1), Some(2), Some(3), None));
    }

    fn index_all(data: &[u8], enc: Enc, start: u64, chunk: usize) -> Vec<u64> {
        let mut ix = LineIndexer::new(enc, start);
        let mut out = vec![start];
        for c in data[start as usize..].chunks(chunk) {
            ix.feed(c, &mut out);
        }
        out
    }

    fn utf16(s: &str, le: bool, bom: bool) -> Vec<u8> {
        let mut v = Vec::new();
        if bom {
            v.extend_from_slice(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
        }
        for u in s.encode_utf16() {
            v.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
        }
        v
    }

    #[test]
    fn utf8_index_is_the_same_for_every_chunk_size() {
        let data = b"one\ntwo\r\n\nfour\nlast";
        let want = vec![0, 4, 9, 10, 15];
        for chunk in 1..=data.len() {
            assert_eq!(index_all(data, Enc::Utf8, 0, chunk), want, "chunk {chunk}");
        }
    }

    #[test]
    fn utf16_index_across_chunk_boundaries() {
        for le in [true, false] {
            let data = utf16("ab\nc\r\nđ\n", le, true);
            let enc = if le { Enc::Utf16Le } else { Enc::Utf16Be };
            let want = vec![2, 8, 14, 18];
            for chunk in 1..=data.len() {
                assert_eq!(index_all(&data, enc, 2, chunk), want, "le {le} chunk {chunk}");
            }
        }
    }

    #[test]
    fn utf16_newline_byte_off_unit_boundary_is_not_a_line_break() {
        // U+0A00 in LE is the bytes 00 0A; with the 0x0A of 'x'-like units around it, a byte
        // scan would find a break, the unit scan must not.
        let data = utf16("\u{0A00}\u{000A}", true, false);
        // "0A00" LE = [00, 0A], "000A" LE = [0A, 00] → only the second unit is a newline.
        assert_eq!(index_all(&data, Enc::Utf16Le, 0, 1), vec![0, 4]);
        assert_eq!(index_all(&data, Enc::Utf16Le, 0, 3), vec![0, 4]);
    }

    #[test]
    fn index_counts_lines() {
        let mut ix = Index { starts: vec![0, 4], scanned: 4, ..Default::default() };
        assert_eq!((ix.lines(), ix.complete()), (1, 1));
        ix.scanned = 6; // "abc\nde"
        assert_eq!((ix.lines(), ix.complete()), (2, 1));
        assert_eq!(ix.range(1), Some((4, 6)));
        let empty = Index { starts: vec![3], scanned: 3, ..Default::default() };
        assert_eq!(empty.lines(), 0);
    }

    #[test]
    fn encoding_detection() {
        assert_eq!(detect_encoding(b"\xEF\xBB\xBFhello"), (Enc::Utf8, 3));
        assert_eq!(detect_encoding(&utf16("hello", true, true)), (Enc::Utf16Le, 2));
        assert_eq!(detect_encoding(&utf16("hello", false, true)), (Enc::Utf16Be, 2));
        assert_eq!(detect_encoding(&utf16("no bom but utf-16 text", true, false)), (Enc::Utf16Le, 0));
        assert_eq!(detect_encoding(&utf16("no bom but utf-16 text", false, false)), (Enc::Utf16Be, 0));
        assert_eq!(detect_encoding("plain ascii and tiếng Việt".as_bytes()), (Enc::Utf8, 0));
        assert_eq!(detect_encoding(b""), (Enc::Utf8, 0));
    }

    #[test]
    fn utf16_decoding() {
        let le = utf16("Xin chào 👋\r\n", true, false);
        assert_eq!(decode(&le, Enc::Utf16Le), "Xin chào 👋");
        let be = utf16("Lỗi\n", false, false);
        assert_eq!(decode(&be, Enc::Utf16Be), "Lỗi");
        // A lone surrogate and an odd trailing byte become replacement chars, not a panic.
        assert_eq!(decode(&[0x00, 0xD8, 0x41, 0x00, 0x42], Enc::Utf16Le), "\u{FFFD}A\u{FFFD}");
        assert_eq!(decode(b"ok\xFF\r\n", Enc::Utf8), "ok\u{FFFD}");
    }

    #[test]
    fn text_levels() {
        assert_eq!(detect_level("2024-01-01 12:00:00 ERROR db: timeout"), Some(Level::Error));
        assert_eq!(detect_level("2024-01-01T12:00:00Z [warn] disk 91%"), Some(Level::Warn));
        assert_eq!(detect_level("ts=1 level=info msg=started"), Some(Level::Info));
        assert_eq!(detect_level("12:00 <debug> cache miss"), Some(Level::Debug));
        assert_eq!(detect_level("[TRACE] enter fn"), Some(Level::Trace));
        assert_eq!(detect_level("FATAL boom"), Some(Level::Error));
        assert_eq!(detect_level("WARNING: deprecated"), Some(Level::Warn));
        assert_eq!(detect_level("E/ActivityManager( 123): crash"), Some(Level::Error));
        assert_eq!(detect_level("12:00:01 [I] ready"), Some(Level::Info));
        assert_eq!(detect_level("Info: starting"), Some(Level::Info));
        // Serilog, .NET console, klog.
        assert_eq!(detect_level("[10:00:00 WRN] slow"), Some(Level::Warn));
        assert_eq!(detect_level("fail: Microsoft.Hosting[0]"), Some(Level::Error));
        assert_eq!(detect_level("W0501 10:00:00.123456       1 a.go:42] late"), Some(Level::Warn));
        assert_eq!(detect_level("E0501 no time after it"), None);
        assert_eq!(detect_level("I0é"), None);
        // Plain words in a message are not levels.
        assert_eq!(detect_level("the error was ignored and info is fine"), None);
        assert_eq!(detect_level("I am here"), None);
        assert_eq!(detect_level("MY_ERROR_CODE 42"), None);
        assert_eq!(detect_level("    at com.example.Main.run(Main.java:10)"), None);
    }

    #[test]
    fn json_levels_and_pretty() {
        let (lv, pretty) = analyze(r#"{"level":"warn","msg":"slow"}"#);
        assert_eq!(lv, Some(Level::Warn));
        assert!(pretty.unwrap().contains("\n  \"msg\": \"slow\""));
        assert_eq!(detect_level(r#"{"level":50,"msg":"x"}"#), Some(Level::Error));
        assert_eq!(detect_level(r#"{"level":30,"msg":"x"}"#), Some(Level::Info));
        assert_eq!(detect_level(r#"{"severity":"DEBUG"}"#), Some(Level::Debug));
        assert_eq!(detect_level(r#"{"@l":"Warning","@mt":"x"}"#), Some(Level::Warn));
        assert_eq!(detect_level(r#"{"log":{"level":"error"}}"#), Some(Level::Error));
        assert_eq!(detect_level(r#"{"msg":"no level"}"#), None);
        // Not JSON: falls back to the text rules.
        assert_eq!(analyze("{broken ERROR").0, Some(Level::Error));
        assert!(analyze("{broken ERROR").1.is_none());
    }

    const LOG: [&str; 7] = [
        "10:00 INFO start",
        "10:01 ERROR failed to connect",
        "    at db.connect",
        "10:02 DEBUG retry",
        "10:03 WARN Slow query",
        "{\"level\":\"error\",\"msg\":\"panic\"}",
        "10:04 INFO done",
    ];

    fn spec(q: &str) -> FilterSpec {
        FilterSpec { query: q.into(), ..Default::default() }
    }

    #[test]
    fn filter_text_and_case() {
        assert_eq!(filter_lines(&LOG, &spec("slow")).unwrap(), vec![4]);
        let cs = FilterSpec { case: true, ..spec("slow") };
        assert_eq!(filter_lines(&LOG, &cs).unwrap(), Vec::<u64>::new());
        // Plain text is literal: dots and brackets are not regex.
        assert_eq!(filter_lines(&["a.b", "axb"], &spec("a.b")).unwrap(), vec![0]);
        assert!(!spec("").active());
    }

    #[test]
    fn filter_regex() {
        let re = FilterSpec { regex: true, ..spec(r"^10:0[13]") };
        assert_eq!(filter_lines(&LOG, &re).unwrap(), vec![1, 4]);
        let bad = FilterSpec { regex: true, ..spec("(") };
        assert!(filter_lines(&LOG, &bad).is_err());
    }

    #[test]
    fn filter_levels_keep_continuation_lines() {
        let mut s = FilterSpec::default();
        s.levels = [true, false, false, false, false];
        assert!(s.active());
        // The stack line under the ERROR stays; the JSON error counts too.
        assert_eq!(filter_lines(&LOG, &s).unwrap(), vec![1, 2, 5]);
        let both = FilterSpec { levels: [false, true, true, false, false], ..spec("o") };
        // "o" also matches the INFO / WARN words themselves (case-insensitive).
        assert_eq!(filter_lines(&LOG, &both).unwrap(), vec![0, 4, 6]);
    }

    #[test]
    fn peek_does_not_carry_level() {
        let mut s = FilterSpec::default();
        s.levels = [true, false, false, false, false];
        let mut m = Matcher::new(&s).unwrap();
        assert!(m.test("ERROR x"));
        assert!(!m.peek("INFO y"));
        assert!(m.test("  continuation of the error"));
    }

    fn day(y: u32, m: u32, d: u32) -> Option<i32> {
        day_number(y, m, d)
    }

    #[test]
    fn timestamps_in_common_formats() {
        let at = |h: u32, m: u32, s: u32, f: u32| ((h * 60 + m) * 60 + s) * 1000 + f;
        let d = day(2024, 5, 1);
        assert_eq!(parse_ts("2024-05-01T10:00:00.123Z INFO x"), Some(Ts { day: d, ms: at(10, 0, 0, 123) }));
        assert_eq!(parse_ts("2024-05-01 10:00:00,5 WARN y"), Some(Ts { day: d, ms: at(10, 0, 0, 500) }));
        assert_eq!(parse_ts("[2024/05/01 23:59:59] boot"), Some(Ts { day: d, ms: at(23, 59, 59, 0) }));
        assert_eq!(parse_ts(r#"{"time":"2024-05-01T10:00:01+07:00","level":"info"}"#), Some(Ts { day: d, ms: at(10, 0, 1, 0) }));
        assert_eq!(parse_ts(r#"127.0.0.1 - - [01/May/2024:10:00:02 +0700] "GET / HTTP/1.1" 200"#), Some(Ts { day: d, ms: at(10, 0, 2, 0) }));
        let sys = parse_ts("May  1 10:00:03 host sshd[42]: ok").unwrap();
        assert_eq!(sys.ms, at(10, 0, 3, 0));
        assert!(sys.day.is_some());
        assert_eq!(parse_ts("I0501 10:00:03.250000       1 a.go:42] ok"), Some(Ts { day: sys.day, ms: at(10, 0, 3, 250) }));
        assert_eq!(parse_ts("10:00 INFO start"), Some(Ts { day: None, ms: at(10, 0, 0, 0) }));
        assert_eq!(parse_ts("[I] 12:30:45.250 ready"), Some(Ts { day: None, ms: at(12, 30, 45, 250) }));
        assert_eq!(parse_ts("2024-05-01 only a date"), Some(Ts { day: d, ms: 0 }));
        // Not stamps.
        assert_eq!(parse_ts("    at com.example.Main.run(Main.java:10)"), None);
        assert_eq!(parse_ts("version 1.22.0 build 42"), None);
        assert_eq!(parse_ts("listening on 10.0.0.1:8080"), None);
        assert_eq!(parse_ts("took 12:30 minutes"), None, "HH:MM alone only at the start");
        assert_eq!(parse_ts("2024-13-45 bad date"), None);
        assert_eq!(parse_ts("25:00:00 no such hour"), None);
    }

    #[test]
    fn time_bounds_and_formatting() {
        let d = day(2024, 5, 1);
        assert_eq!(parse_bound("", false), Ok(None));
        assert_eq!(parse_bound("2024-05-01", false), Ok(Some(Ts { day: d, ms: 0 })));
        assert_eq!(parse_bound("2024-05-01", true), Ok(Some(Ts { day: d, ms: DAY_MS - 1 })));
        assert_eq!(parse_bound(" 2024-05-01 10:00 ", true), Ok(Some(Ts { day: d, ms: 36_000_000 + 59_999 })));
        assert_eq!(parse_bound("2024-05-01T10:00:30", true), Ok(Some(Ts { day: d, ms: 36_030_999 })));
        assert_eq!(parse_bound("10:00:30.5", true), Ok(Some(Ts { day: None, ms: 36_030_500 })));
        assert_eq!(parse_bound("10:00", false), Ok(Some(Ts { day: None, ms: 36_000_000 })));
        for bad in ["yesterday", "2024-05-01 x", "10", "10:00 am", "2024-02-30"] {
            assert_eq!(parse_bound(bad, false), Err(()), "{bad}");
        }
        for s in ["2024-05-01 10:00:30", "2024-05-01 10:00:30.250", "23:59:59.999"] {
            let t = parse_bound(s, false).unwrap().unwrap();
            assert_eq!(fmt_ts(t), s);
            assert_eq!(parse_bound(&fmt_ts(t), true).unwrap().unwrap().ms, t.ms + if s.contains('.') { 0 } else { 999 });
        }
        // Mixed: a time-only bound compares the time of day.
        let line = Ts { day: d, ms: 36_000_000 };
        assert!(ts_in(line, parse_bound("09:00", false).unwrap(), parse_bound("10:00", true).unwrap()));
        assert!(!ts_in(line, parse_bound("2024-05-02", false).unwrap(), None));
        assert_eq!(Ts::from_key(Ts { day: d, ms: 5 }.key(), true), Ts { day: d, ms: 5 });
    }

    #[test]
    fn time_range_filter_keeps_continuation_lines() {
        let log = [
            "starting (no stamp yet)",
            "2024-05-01 09:59:59 INFO a",
            "2024-05-01 10:00:00 ERROR b",
            "    at stack.frame",
            "2024-05-01 10:05:00 WARN c",
            "2024-05-01 10:10:00 INFO d",
        ];
        let s = FilterSpec { from: parse_bound("2024-05-01 10:00", false).unwrap(), to: parse_bound("2024-05-01 10:05", true).unwrap(), ..Default::default() };
        assert!(s.active());
        assert_eq!(filter_lines(&log, &s).unwrap(), vec![2, 3, 4]);
        // Together with a level filter and text.
        let s2 = FilterSpec { levels: [true, false, false, false, false], ..s.clone() };
        assert_eq!(filter_lines(&log, &s2).unwrap(), vec![2, 3]);
        let open = FilterSpec { to: parse_bound("10:00", true).unwrap(), ..Default::default() };
        assert_eq!(filter_lines(&log, &open).unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn histogram_counts_coarsens_and_columns() {
        let d = day(2024, 5, 1);
        let mut h = Hist::default();
        h.add(Ts { day: d, ms: 0 }, Some(Level::Error));
        h.add(Ts { day: d, ms: 500 }, Some(Level::Info));
        h.add(Ts { day: d, ms: 2_000 }, None);
        assert!(h.dated);
        assert_eq!(h.buckets.len(), 2);
        let (start, w, cols) = h.columns(3).unwrap();
        assert_eq!(start, Ts { day: d, ms: 0 }.key());
        assert_eq!(w, 1000);
        assert_eq!(cols[0], [1, 0, 1, 0, 0, 0]);
        assert_eq!(cols[2], [0, 0, 0, 0, 0, 1]);
        // Many seconds: the buckets grow so their number stays bounded; nothing is lost.
        let mut big = Hist::default();
        for s in 0..20_000u32 {
            big.add(Ts { day: None, ms: s * 1000 }, Some(Level::Warn));
        }
        assert!(big.buckets.len() <= HIST_MAX_BUCKETS);
        assert!(big.res > 1000);
        assert_eq!(big.buckets.values().map(|c| c[1] as u64).sum::<u64>(), 20_000);
        // Merging two halves gives the same counts as one pass.
        let (mut a, mut b) = (Hist::default(), Hist::default());
        a.add(Ts { day: d, ms: 0 }, Some(Level::Error));
        b.add(Ts { day: d, ms: 0 }, Some(Level::Error));
        b.no_ts = 2;
        a.merge(b);
        assert_eq!(a.buckets.values().next().unwrap()[0], 2);
        assert_eq!(a.no_ts, 2);
        assert!(Hist::default().columns(10).is_none());
    }

    #[test]
    fn workers_idle_while_the_page_is_hidden() {
        let sh = Shared::new(false);
        assert!(!sh.hidden(), "untracked (tests): never hidden");
        let sh = Shared::new(true);
        assert!(!sh.hidden());
        *sh.seen.lock().unwrap() = Some(Instant::now() - Duration::from_secs(10));
        assert!(sh.hidden());
        // A parked worker is woken when the page shows the file again.
        let sh = Arc::new(sh);
        let s2 = sh.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        // Taken here, not in the thread: that may start a moment after the wait below does.
        let t0 = Instant::now();
        let th = std::thread::spawn(move || {
            let _reg = s2.register();
            s2.idle(POLL);
            let _ = tx.send(());
            t0.elapsed()
        });
        // Hidden and not following: it parks with no timeout and stays asleep until woken.
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err(), "a hidden worker must stay parked");
        assert_eq!(sh.threads.lock().unwrap().len(), 1);
        sh.mark_seen();
        assert!(!sh.hidden());
        let slept = th.join().unwrap();
        assert!(slept >= Duration::from_millis(600) && slept < Duration::from_secs(30), "woken by the page: {slept:?}");
        // The ended worker left the wake list.
        assert!(sh.threads.lock().unwrap().is_empty());
        // Following keeps the short poll even when hidden.
        *sh.seen.lock().unwrap() = Some(Instant::now() - Duration::from_secs(10));
        sh.follow.store(true, Ordering::Relaxed);
        let t0 = Instant::now();
        sh.idle(Duration::from_millis(10));
        assert!(t0.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn dropping_a_job_wakes_its_parked_worker() {
        let sh = Arc::new(Shared::new(true));
        *sh.seen.lock().unwrap() = Some(Instant::now() - Duration::from_secs(10));
        let cancel = Arc::new(AtomicBool::new(false));
        let (s2, c2) = (sh.clone(), cancel.clone());
        let h = std::thread::spawn(move || {
            let _reg = s2.register();
            while !c2.load(Ordering::Relaxed) {
                s2.idle(POLL);
            }
        });
        std::thread::sleep(Duration::from_millis(100));
        let job = HistJob { cancel, out: Arc::new(Mutex::new(HistOut::default())), thread: Some(h.thread().clone()) };
        drop(job);
        h.join().unwrap();
        assert!(sh.threads.lock().unwrap().is_empty());
    }

    #[test]
    fn filter_out_rows() {
        let o = FilterOut { matches: vec![2, 5, 9], tail: Some(12), ..Default::default() };
        assert_eq!(o.rows(), 4);
        assert_eq!(o.line(3), Some(12));
        assert_eq!(o.line(4), None);
        assert_eq!(o.row_of(5), 1);
        assert_eq!(o.row_of(6), 2);
        assert!(o.contains(12) && o.contains(9) && !o.contains(3));
    }

    #[test]
    fn small_helpers() {
        assert_eq!(fmt_count(1234567), "1,234,567");
        assert_eq!(fmt_count(12), "12");
        assert_eq!(parse_line_no(" 1,234 "), Some(1233));
        assert_eq!(parse_line_no("0"), None);
        assert_eq!(parse_line_no("abc"), None);
        assert_eq!(fmt_size(512), "512 B");
        assert_eq!(fmt_size(1536), "1.5 KB");
        let mut r = vec!["a".to_string(), "b".to_string()];
        push_recent(&mut r, "B");
        assert_eq!(r, vec!["B", "a"]);
    }

    #[test]
    fn worker_indexes_a_real_file_and_follows_growth_and_truncation() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("devsuite-logview-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        std::fs::write(&path, "a\nbb\n").unwrap();
        let sh = Arc::new(Shared::new(false));
        let (p2, s2) = (path.clone(), sh.clone());
        let th = std::thread::spawn(move || index_worker(p2, s2, egui::Context::default()));
        let wait = |f: &dyn Fn(&Index) -> bool| {
            for _ in 0..200 {
                if f(&sh.index.read().unwrap()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        assert!(wait(&|ix| ix.lines() == 2 && !ix.indexing));
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"ccc\ndd").unwrap();
        assert!(wait(&|ix| ix.lines() == 4 && ix.scanned == 11));
        let g = sh.index.read().unwrap().generation;
        std::fs::write(&path, "new\n").unwrap();
        assert!(wait(&|ix| ix.generation > g && ix.lines() == 1));
        sh.stop.store(true, Ordering::Relaxed);
        th.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_worker_on_a_utf16_file_with_an_unfinished_last_line() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-test16-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app16.log");
        std::fs::write(&path, utf16("INFO a\r\nERROR b\r\n  at x\r\nINFO c\r\nERROR tail", true, true)).unwrap();
        let sh = Arc::new(Shared::new(false));
        let (p2, s2) = (path.clone(), sh.clone());
        let ti = std::thread::spawn(move || index_worker(p2, s2, egui::Context::default()));
        let s = FilterSpec { levels: [true, false, false, false, false], ..Default::default() };
        let cancel = Arc::new(AtomicBool::new(false));
        let out = Arc::new(Mutex::new(FilterOut::default()));
        let (p3, s3, c3, o3) = (path.clone(), sh.clone(), cancel.clone(), out.clone());
        let m = Matcher::new(&s).unwrap();
        let tf_ = std::thread::spawn(move || filter_worker(p3, s3, m, c3, o3, egui::Context::default()));
        let mut ok = false;
        for _ in 0..200 {
            let o = out.lock().unwrap();
            if o.caught_up && o.matches == vec![1, 2] && o.tail == Some(4) {
                ok = true;
                break;
            }
            drop(o);
            std::thread::sleep(Duration::from_millis(50));
        }
        let (got, tail) = { let o = out.lock().unwrap(); (o.matches.clone(), o.tail) };
        cancel.store(true, Ordering::Relaxed);
        sh.stop.store(true, Ordering::Relaxed);
        assert!(ok, "matches {got:?} tail {tail:?}");
        assert_eq!(sh.index.read().unwrap().enc, Enc::Utf16Le);
        ti.join().unwrap();
        tf_.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn highlight_rules_compile_and_report_errors() {
        let rules = vec![
            HlRule { pattern: r"id=\d+".into(), color: [1, 2, 3], on: true },
            HlRule { pattern: "(".into(), color: [0, 0, 0], on: true },
            HlRule { pattern: "off".into(), color: [0, 0, 0], on: false },
            HlRule { pattern: String::new(), color: [0, 0, 0], on: true },
        ];
        let (re, errs) = compile_rules(&rules);
        assert_eq!(re.len(), 1, "only the valid, enabled, non-empty rule");
        assert_eq!(re[0].1, Color32::from_rgb(1, 2, 3));
        assert!(re[0].0.is_match("ID=42"), "case-insensitive");
        assert!(errs[0].is_none() && errs[1].is_some() && errs[2].is_none() && errs[3].is_none());
        assert!(compile_rules(&sample_rules()).1.iter().all(|e| e.is_none()));
    }

    #[test]
    fn paint_runs_give_priority_to_the_first_layer() {
        // "abcdefghij": search hit 2..5, rule A 0..3, rule B 4..8.
        let runs = paint_runs(10, &[vec![(2, 5)], vec![(0, 3)], vec![(4, 8)]]);
        assert_eq!(runs, vec![(0, 2, Some(1)), (2, 5, Some(0)), (5, 8, Some(2)), (8, 10, None)]);
        assert_eq!(paint_runs(4, &[vec![]]), vec![(0, 4, None)]);
        assert_eq!(paint_runs(0, &[vec![(0, 3)]]), vec![]);
        // Ranges past the end are cut.
        assert_eq!(paint_runs(3, &[vec![(1, 9)]]), vec![(0, 1, None), (1, 3, Some(0))]);
        // Multi-byte text keeps char boundaries when the ranges do.
        let s = "lỗi ở đây";
        let re = Regex::new("ở").unwrap();
        for (a, b, _) in paint_runs(s.len(), &[match_ranges(&re, s)]) {
            assert!(s.is_char_boundary(a) && s.is_char_boundary(b));
        }
    }

    #[test]
    fn bookmarks_step_and_store() {
        let m: BTreeSet<u64> = [3, 10, 42].into_iter().collect();
        assert_eq!(step_mark(&m, Some(3), true), Some(10));
        assert_eq!(step_mark(&m, Some(5), true), Some(10));
        assert_eq!(step_mark(&m, Some(42), true), Some(3), "wraps");
        assert_eq!(step_mark(&m, Some(10), false), Some(3));
        assert_eq!(step_mark(&m, Some(3), false), Some(42), "wraps back");
        assert_eq!(step_mark(&m, None, true), Some(3));
        assert_eq!(step_mark(&m, None, false), Some(42));
        assert_eq!(step_mark(&BTreeSet::new(), Some(1), true), None);
        let mut list = vec![("C:\\a.log".to_string(), vec![1]), ("C:\\b.log".to_string(), vec![2])];
        store_marks(&mut list, "c:\\B.LOG", &m);
        assert_eq!(list[0], ("c:\\B.LOG".to_string(), vec![3, 10, 42]));
        assert_eq!(list.len(), 2);
        store_marks(&mut list, "C:\\a.log", &BTreeSet::new());
        assert_eq!(list.len(), 1, "no marks: the file is dropped");
        for i in 0..(MAX_MARK_FILES + 5) {
            store_marks(&mut list, &format!("f{i}"), &m);
        }
        assert_eq!(list.len(), MAX_MARK_FILES);
    }

    #[test]
    fn saved_settings_read_old_files() {
        let s: Saved = serde_json::from_str(r#"{"recent":["a"],"wrap":true}"#).unwrap();
        assert!(s.rules.is_empty() && s.marks.is_empty() && s.wrap);
        let r: HlRule = serde_json::from_str(r#"{"pattern":"x","color":[1,2,3]}"#).unwrap();
        assert!(r.on, "a rule without `on` is enabled");
    }

    #[test]
    fn export_writes_whole_lines_to_a_new_file() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("app.log");
        let long = "x".repeat(MAX_LINE_READ as usize + 10);
        std::fs::write(&src, format!("one\r\ntwo\n{long}\nlast")).unwrap();
        let ranges = vec![(0, 5), (9, 9 + long.len() as u64 + 1), (9 + long.len() as u64 + 1, 9 + long.len() as u64 + 5)];
        let dest = dir.join("out.log");
        let n = export_lines(&src, Enc::Utf8, &ranges, &dest, &AtomicBool::new(false)).unwrap();
        assert_eq!(n, 3);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), format!("one\n{long}\nlast\n"));
        // UTF-16 lines come out as UTF-8.
        let src16 = dir.join("app16.log");
        std::fs::write(&src16, utf16("Lỗi\r\nok", true, true)).unwrap();
        let dest16 = dir.join("out16.log");
        export_lines(&src16, Enc::Utf16Le, &[(2, 12), (12, 16)], &dest16, &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read_to_string(&dest16).unwrap(), "Lỗi\nok\n");
        // Cancelled before it starts: an error, not a full file, and the file already there is
        // left as it was, with no temporary file beside it.
        assert!(export_lines(&src, Enc::Utf8, &ranges, &dest, &AtomicBool::new(true)).is_err());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), format!("one\n{long}\nlast\n"));
        assert!(!dir.join("out.log.part").exists());
        // A source that cannot be read: an error, and no file at all.
        let none = dir.join("never.log");
        assert!(export_lines(&dir.join("missing.log"), Enc::Utf8, &ranges, &none, &AtomicBool::new(false)).is_err());
        assert!(!none.exists() && !dir.join("never.log.part").exists());
        // The source is never changed.
        assert!(std::fs::read_to_string(&src).unwrap().starts_with("one\r\n"));
        // Not even when it is called like a temporary file of the new one.
        for (k, name) in ["new.log.part".to_string(), format!("new.log.{}-0.part", std::process::id())].iter().enumerate() {
            let part = dir.join(name);
            std::fs::write(&part, "a\nb\n").unwrap();
            let to = dir.join("new.log");
            assert_eq!(export_lines(&part, Enc::Utf8, &[(0, 2), (2, 4)], &to, &AtomicBool::new(false)).unwrap(), 2, "{k}");
            assert_eq!(std::fs::read_to_string(&part).unwrap(), "a\nb\n");
            assert_eq!(std::fs::read_to_string(&to).unwrap(), "a\nb\n");
        }
        let left = std::fs::read_dir(&dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part")).count();
        assert_eq!(left, 2, "only the two logs made here");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn context_lines_around_matches() {
        let run = |n: u64, hits: &[u64], lines: u64| {
            let mut c = Context::new(n);
            let mut out = Vec::new();
            for l in 0..lines {
                c.feed(l, hits.contains(&l), &mut out);
            }
            (out, c.wants_next())
        };
        // Two groups; the overlapping context of 5 and 6 is shown once.
        assert_eq!(run(2, &[5, 6, 15], 20).0, vec![3, 4, 5, 6, 7, 8, 13, 14, 15, 16, 17]);
        // At the start of the file, and a match whose after-context runs past the end.
        assert_eq!(run(2, &[0, 9], 10), (vec![0, 1, 2, 7, 8, 9], true));
        // Groups that touch are not repeated.
        assert_eq!(run(1, &[2, 4], 10).0, vec![1, 2, 3, 4, 5]);
        // No context: only the matches.
        assert_eq!(run(0, &[1, 3], 5), (vec![1, 3], false));
        // The lines that would go before a match, without the ones shown already.
        let mut c = Context::new(3);
        assert_eq!(c.before(1), 0..1);
        assert_eq!(c.before(10), 7..10);
        let mut out = Vec::new();
        c.feed(5, true, &mut out);
        assert_eq!(c.before(6), 6..6);
        c.feed(6, false, &mut out);
        c.feed(7, false, &mut out);
        c.feed(8, false, &mut out);
        assert_eq!(c.before(10), 9..10);
        assert_eq!(c.before(20), 17..20);
    }

    #[test]
    fn filter_out_new_rows_and_provisional_context() {
        let mut o = FilterOut { matches: vec![2, 5, 9], tail: Some(12), ..Default::default() };
        assert_eq!(o.rows_from(0), 4);
        assert_eq!(o.rows_from(5), 3);
        assert_eq!(o.rows_from(6), 2);
        assert_eq!(o.rows_from(12), 1);
        assert_eq!(o.rows_from(13), 0);
        o.tail = None;
        assert_eq!(o.rows_from(10), 0);
        // Context before a matching unfinished last line: added, replaced, then dropped.
        assert!(o.set_provisional(&[10, 11]));
        assert_eq!((o.matches.clone(), o.provisional), (vec![2, 5, 9, 10, 11], 2));
        assert!(!o.set_provisional(&[10, 11]));
        assert!(o.set_provisional(&[11]));
        assert_eq!(o.matches, vec![2, 5, 9, 11]);
        assert!(o.set_provisional(&[]));
        assert_eq!((o.matches.clone(), o.provisional), (vec![2, 5, 9], 0));
        assert!(!o.set_provisional(&[]));
    }

    #[test]
    fn filter_out_tells_matches_from_context() {
        let o = FilterOut { matches: vec![0, 1, 2, 6, 7], hits: vec![1, 7], with_context: true, tail: Some(8), tail_hit: false, ..Default::default() };
        assert_eq!(o.rows(), 6);
        assert_eq!(o.hit_count(), 2);
        assert!(o.is_hit(1) && o.is_hit(7) && !o.is_hit(0) && !o.is_hit(8));
        assert!(o.contains(0) && o.contains(8));
        assert_eq!(o.all_hits(), vec![1, 7]);
        let o = FilterOut { tail_hit: true, ..o };
        assert_eq!((o.hit_count(), o.all_hits()), (3, vec![1, 7, 8]));
        // Without context the shown lines are the matches.
        let plain = FilterOut { matches: vec![2, 5], tail: Some(9), tail_hit: true, ..Default::default() };
        assert_eq!((plain.hit_count(), plain.all_hits()), (3, vec![2, 5, 9]));
        assert!(plain.is_hit(5) && !plain.is_hit(3));
    }

    #[test]
    fn access_log_status_gives_the_level() {
        let line = |req: &str, code: &str| format!("1.2.3.4 - - [01/May/2024:10:00:02 +0700] \"GET {req} HTTP/1.1\" {code} 512 \"-\" \"curl\"");
        assert_eq!(detect_level(&line("/", "200")), Some(Level::Info));
        assert_eq!(detect_level(&line("/", "404")), Some(Level::Warn));
        assert_eq!(detect_level(&line("/", "502")), Some(Level::Error));
        // The words of the request are not its level; one written before it is.
        assert_eq!(detect_level(&line("/logs?level=error", "200")), Some(Level::Info));
        assert_eq!(detect_level("DEBUG \"GET / HTTP/1.1\" 500"), Some(Level::Debug));
        assert_eq!(detect_level("\"GET / HTTP/1.1\" 2000"), None);
        assert_eq!(detect_level("speaks HTTP/1.1 only"), None);
    }

    #[test]
    fn json_time_fields() {
        let ms = 1_714_550_400_123i64;
        let want = epoch_ts(ms).unwrap();
        assert_eq!(want.ms % 1000, 123);
        assert_eq!(parse_ts(r#"{"level":30,"time":1714550400123,"msg":"x"}"#), Some(want));
        assert_eq!(parse_ts(r#"{"ts":1714550400.123456}"#), Some(want));
        assert_eq!(parse_ts(r#"{"ts":1714550400123456789}"#), Some(want));
        assert_eq!(parse_ts(r#"{"ts": 1714550400}"#), epoch_ts(1_714_550_400_000));
        // The last field, after a long message with another time in it.
        let long = format!(r#"{{"msg":"at 11:22:33 {}","timestamp":"2024-05-01T10:00:00.5Z"}}"#, "é".repeat(300));
        assert_eq!(parse_ts(&long), Some(Ts { day: day(2024, 5, 1), ms: 36_000_500 }));
        // A duration is not a time.
        assert_eq!(parse_ts(r#"{"time":152,"msg":"x"}"#), None);
    }

    #[test]
    fn histogram_columns_hold_whole_buckets() {
        let mut h = Hist::default();
        for s in 0..40u32 {
            h.add(Ts { day: None, ms: s * 1000 }, None);
        }
        let (_, w, cols) = h.columns(80).unwrap();
        assert_eq!((w, cols.len()), (1000, 40));
        assert!(cols.iter().all(|c| c[5] == 1));
        let (_, w, cols) = h.columns(15).unwrap();
        assert_eq!((w, cols.len()), (3000, 14));
        assert_eq!(cols.iter().map(|c| c[5]).sum::<u32>(), 40);
    }

    #[test]
    fn stepping_through_matches() {
        let all = [3, 10, 20];
        assert_eq!(step_hit(&all, Some(3), 0, true), Some((10, false)));
        assert_eq!(step_hit(&all, Some(20), 0, true), Some((3, true)));
        assert_eq!(step_hit(&all, Some(3), 0, false), Some((20, true)));
        // Without a cursor: from the top of the view.
        assert_eq!(step_hit(&all, None, 10, true), Some((10, false)));
        assert_eq!(step_hit(&all, None, 10, false), Some((3, false)));
        assert_eq!(step_hit(&[], None, 0, true), None);
    }

    #[test]
    fn long_line_shows_the_text_around_its_match() {
        let raw = format!("{}needle{}", "é".repeat(9_000), "z".repeat(9_000));
        let re = Regex::new("needle").unwrap();
        let (shown, skip) = shown_text(&raw, false, Some(&re));
        assert_eq!(skip, 8_800);
        assert!(shown.starts_with("… é") && shown.ends_with("z …") && shown.contains("needle"));
        assert_eq!(shown_text(&raw, false, None).1, 0);
        assert_eq!(shown_text("a\tb", false, Some(&re)), ("a    b".to_string(), 0));
        // Places go both ways.
        let at = raw_to_shown(&raw, skip, 9_000);
        assert_eq!((at, shown_to_raw(&raw, skip, at)), (202, 9_000));
        assert_eq!(shown_to_raw(&raw, skip, 0), skip);
        assert_eq!(shown_to_raw(&raw, skip, 99_999), skip + MAX_SHOW_CHARS);
    }

    #[test]
    fn text_places_with_tabs() {
        // "a", a tab drawn as chars 1..5, "b".
        let got: Vec<usize> = (0..=6).map(|i| shown_to_raw("a\tb", 0, i)).collect();
        assert_eq!(got, vec![0, 1, 1, 1, 2, 2, 3]);
        assert_eq!((0..=3).map(|i| raw_to_shown("a\tb", 0, i)).collect::<Vec<_>>(), vec![0, 1, 5, 6]);
        assert_eq!(char_slice("aéb", 1, 3), "éb");
    }

    #[test]
    fn double_click_takes_a_word() {
        let word = |s: &str, at: usize| word_span(s, at).map(|(a, b)| char_slice(s, a, b));
        assert_eq!(word("from 10.0.4.17:5432.", 7).as_deref(), Some("10.0.4.17"));
        assert_eq!(word("id=7f3c-9b1e, ok", 5).as_deref(), Some("7f3c-9b1e"));
        assert_eq!(word("Đơn hàng.", 9).as_deref(), Some("hàng"));
        // Just after the last letter still counts; between two spaces nothing does.
        assert_eq!(word("abc  d", 3).as_deref(), Some("abc"));
        assert_eq!(word("abc  d", 4), None);
        assert_eq!(word(" - ", 1), None);
        assert_eq!(word("", 0), None);
    }

    #[test]
    fn exclude_from_the_menu_adds_up() {
        let mut s = spec("a.b");
        add_exclude(&mut s, "x.y");
        assert_eq!((s.exclude.as_str(), s.regex), ("x.y", false));
        add_exclude(&mut s, "p|q");
        assert_eq!((s.query.as_str(), s.exclude.as_str(), s.regex), (r"a\.b", r"x\.y|p\|q", true));
        assert_eq!(filter_lines(&["a.b", "a.b x.y", "a.b p|q", "axb"], &s).unwrap(), vec![0]);
    }

    #[test]
    fn new_lines_since_the_view_followed() {
        assert_eq!(new_lines(None, 100), 0);
        assert_eq!(new_lines(Some(90), 100), 10);
        // The file shrank (rotated): nothing new.
        assert_eq!(new_lines(Some(90), 10), 0);
    }

    #[test]
    fn exclude_hides_matching_lines() {
        let ex = FilterSpec { exclude: "info".into(), ..Default::default() };
        assert!(ex.active());
        // Case-insensitive by default; the JSON error and the stack line stay.
        assert_eq!(filter_lines(&LOG, &ex).unwrap(), vec![1, 2, 3, 4, 5]);
        let both = FilterSpec { exclude: "retry".into(), ..spec("10:0") };
        assert_eq!(filter_lines(&LOG, &both).unwrap(), vec![0, 1, 4, 6]);
        let re = FilterSpec { regex: true, exclude: "^10:0[0-2]".into(), ..Default::default() };
        assert_eq!(filter_lines(&LOG, &re).unwrap(), vec![2, 4, 5, 6]);
        // Literal unless regex: "a.b" does not hide "axb".
        let lit = FilterSpec { exclude: "a.b".into(), ..Default::default() };
        assert_eq!(filter_lines(&["a.b", "axb"], &lit).unwrap(), vec![1]);
        let bad = FilterSpec { regex: true, exclude: "(".into(), ..Default::default() };
        assert!(Matcher::new(&bad).is_err());
        assert!(spec_pattern(&bad, &bad.exclude).is_err() && spec_pattern(&bad, &bad.query).unwrap().is_none());
    }

    #[test]
    fn detect_level_agrees_with_analyze() {
        for l in LOG.iter().copied().chain(["{\"level\":10}", "{\"msg\":\"x\"} ERROR", "{ not json } WARN", "[]", ""]) {
            assert_eq!(detect_level(l), analyze(l).0, "{l}");
        }
    }

    #[test]
    fn line_break_length_at_the_end() {
        assert_eq!(line_break_len(b"abc\r\n", Enc::Utf8, false), 2);
        assert_eq!(line_break_len(b"abc", Enc::Utf8, false), 0);
        assert_eq!(line_break_len(b"\n", Enc::Utf8, false), 1);
        assert_eq!(line_break_len(&utf16("ab\r\n", true, false), Enc::Utf16Le, false), 4);
        assert_eq!(line_break_len(&utf16("ab\n", false, false), Enc::Utf16Be, false), 2);
        // U+0A00 is not a line break even though one of its bytes is 0x0A.
        assert_eq!(line_break_len(&utf16("\u{0A00}", true, false), Enc::Utf16Le, false), 0);
        assert_eq!(line_break_len(&utf16("ab\n", true, false), Enc::Utf16Le, true), 0);
    }

    #[test]
    fn export_streams_a_line_longer_than_one_piece() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-export-big-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // UTF-16 whose emoji (a surrogate pair) straddles the first piece boundary.
        let units_before = EXPORT_CHUNK / 2 - 1;
        let text = format!("{}👋b\r\nnext", "a".repeat(units_before));
        let src = dir.join("big16.log");
        let bytes = utf16(&text, true, true);
        std::fs::write(&src, &bytes).unwrap();
        let first_end = 2 + 2 * (units_before as u64 + 2 + 1 + 2);
        let dest = dir.join("big16.out");
        export_lines(&src, Enc::Utf16Le, &[(2, first_end), (first_end, bytes.len() as u64)], &dest, &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), format!("{}👋b\nnext\n", "a".repeat(units_before)));
        // UTF-8 over several pieces comes out byte for byte.
        let long = "é".repeat(EXPORT_CHUNK);
        let src8 = dir.join("big8.log");
        std::fs::write(&src8, format!("{long}\n")).unwrap();
        let dest8 = dir.join("big8.out");
        export_lines(&src8, Enc::Utf8, &[(0, long.len() as u64 + 1)], &dest8, &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read_to_string(&dest8).unwrap(), format!("{long}\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_gives_its_own_time_bound() {
        assert_eq!(line_bound("2024-05-01 10:00:30 ERROR x").as_deref(), Some("2024-05-01 10:00:30"));
        assert_eq!(line_bound("12:30:45.250 [I] ready").as_deref(), Some("12:30:45.250"));
        assert_eq!(line_bound("    at stack.frame"), None);
        // The bound reads back as the same moment, the whole second for "to".
        let b = line_bound("2024-05-01 10:00:30 ERROR x").unwrap();
        let line = parse_ts("2024-05-01 10:00:30.700 x").unwrap();
        assert!(ts_in(line, parse_bound(&b, false).unwrap(), parse_bound(&b, true).unwrap()));
    }

    #[test]
    fn a_time_of_day_after_a_dated_stamp_takes_its_date() {
        let d = day(2024, 5, 1);
        let dated = Ts { day: d, ms: 36_000_000 };
        let tod = Ts { day: None, ms: 5_000 };
        assert_eq!(next_stamp(Some(dated), Some(tod)), Some(Ts { day: d, ms: 5_000 }));
        assert_eq!(next_stamp(None, Some(tod)), Some(tod));
        assert_eq!(next_stamp(Some(tod), Some(dated)), Some(dated));
        assert_eq!(next_stamp(Some(dated), None), Some(dated));
        assert_eq!(next_stamp(None, None), None);
        // A log that prints the date once: its times belong to that day, not to every day.
        let log = ["Log opened 2024-05-01", "10:00:01 INFO a", "11:30:00 INFO b"];
        let next_day = FilterSpec { from: parse_bound("2024-05-02", false).unwrap(), ..Default::default() };
        assert_eq!(filter_lines(&log, &next_day).unwrap(), Vec::<u64>::new());
        let late = FilterSpec { from: parse_bound("2024-05-01 11:00", false).unwrap(), to: parse_bound("2024-05-01 12:00", true).unwrap(), ..Default::default() };
        assert_eq!(filter_lines(&log, &late).unwrap(), vec![2]);
        // Past midnight the times belong to the next day; a small step back stays on the day.
        let late_night = Ts { day: d, ms: 86_390_000 };
        assert_eq!(next_stamp(Some(late_night), Some(tod)), Some(Ts { day: day(2024, 5, 2), ms: 5_000 }));
        assert_eq!(next_stamp(Some(late_night), Some(Ts { day: None, ms: 86_000_000 })), Some(Ts { day: d, ms: 86_000_000 }));
        let night = ["2024-05-01 23:59:50 INFO a", "00:00:05 INFO b", "00:10:00 INFO c"];
        let may2 = FilterSpec { from: parse_bound("2024-05-02", false).unwrap(), ..Default::default() };
        assert_eq!(filter_lines(&night, &may2).unwrap(), vec![1, 2]);
    }

    #[test]
    fn unreadable_settings_are_kept() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("native-tb-logview.json");
        let k = load_saved(&path);
        assert!(!k.blocked && k.problem.is_none(), "a first start");
        assert!(write_saved(&path, k.blocked, &Saved { recent: vec!["a.log".into()], ..Default::default() }));
        let k = load_saved(&path);
        assert!(!k.blocked && k.value.recent == ["a.log"]);
        let broken = r#"{"marks":[["a.log",[1,2]]],"rules":["#;
        std::fs::write(&path, broken).unwrap();
        let k = load_saved(&path);
        assert!(k.blocked && k.problem.is_some());
        assert!(!write_saved(&path, k.blocked, &k.value));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stamp_without_a_year_is_not_in_the_future() {
        let on = |y, m, d| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(yearless_day(12, 31, on(2025, 1, 2)), day(2024, 12, 31));
        assert_eq!(yearless_day(1, 2, on(2025, 1, 2)), day(2025, 1, 2));
        assert_eq!(yearless_day(1, 3, on(2025, 1, 2)), day(2025, 1, 3), "a day ahead: another time zone");
        assert_eq!(yearless_day(1, 4, on(2025, 1, 2)), day(2024, 1, 4));
        assert_eq!(yearless_day(2, 29, on(2025, 3, 1)), day(2024, 2, 29));
        assert_eq!(yearless_day(13, 1, on(2025, 3, 1)), None);
    }

    #[test]
    fn a_log_opened_empty_gets_its_encoding_later() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        std::fs::write(&path, "").unwrap();
        let sh = Arc::new(Shared::new(false));
        let (p2, s2) = (path.clone(), sh.clone());
        let th = std::thread::spawn(move || index_worker(p2, s2, egui::Context::default()));
        let wait = |f: &dyn Fn(&Index) -> bool| {
            (0..200).any(|_| {
                let ok = f(&sh.index.read().unwrap());
                if !ok {
                    std::thread::sleep(Duration::from_millis(50));
                }
                ok
            })
        };
        let empty = wait(&|ix| ix.generation == 1 && !ix.indexing);
        std::fs::write(&path, utf16("một\r\nhai\r\n", true, true)).unwrap();
        let found = wait(&|ix| ix.enc == Enc::Utf16Le && ix.starts.first() == Some(&2) && ix.lines() == 2);
        sh.stop.store(true, Ordering::Relaxed);
        th.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(empty && found);
    }

    #[test]
    fn workers_do_not_count_lines_they_could_not_read() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-short-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        std::fs::write(&path, "10:00:00 a\n").unwrap();
        // The index knows of three lines; the file gives only the first of them for now.
        let sh = Arc::new(Shared::new(false));
        *sh.index.write().unwrap() = Index { starts: vec![0, 11, 22, 33], scanned: 33, len: 33, generation: 1, indexing: false, ..Default::default() };
        let cancel = Arc::new(AtomicBool::new(false));
        let out = Arc::new(Mutex::new(FilterOut::default()));
        let hist = Arc::new(Mutex::new(HistOut::default()));
        let m = Matcher::new(&FilterSpec { exclude: "zzz".into(), ..Default::default() }).unwrap();
        let (p, s, c, o) = (path.clone(), sh.clone(), cancel.clone(), out.clone());
        let t1 = std::thread::spawn(move || filter_worker(p, s, m, c, o, egui::Context::default()));
        let (p, s, c, o) = (path.clone(), sh.clone(), cancel.clone(), hist.clone());
        let t2 = std::thread::spawn(move || hist_worker(p, s, c, o, egui::Context::default()));
        let wait = |f: &dyn Fn() -> bool| {
            (0..200).any(|_| {
                let ok = f();
                if !ok {
                    std::thread::sleep(Duration::from_millis(50));
                }
                ok
            })
        };
        let failed = wait(&|| {
            let (o, h) = (out.lock().unwrap(), hist.lock().unwrap());
            o.error.is_some() && h.error.is_some() && !o.caught_up && !h.caught_up && o.done == 0 && h.done == 0 && o.matches.is_empty()
        });
        std::fs::write(&path, "10:00:00 a\n10:00:01 b\n10:00:02 c\n").unwrap();
        let healed = wait(&|| {
            let (o, h) = (out.lock().unwrap(), hist.lock().unwrap());
            o.error.is_none() && h.error.is_none() && o.caught_up && h.caught_up && o.matches == [0, 1, 2] && h.hist.buckets.len() == 3
        });
        cancel.store(true, Ordering::Relaxed);
        sh.stop.store(true, Ordering::Relaxed);
        t1.join().unwrap();
        t2.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failed, "the error shows and nothing is counted");
        assert!(healed, "the lines are read once they can be");
    }

    #[test]
    fn a_span_back_from_the_last_line() {
        let d = day(2024, 5, 1);
        assert_eq!(back_from(Ts { day: d, ms: 600_000 }, 300_000), Ts { day: d, ms: 300_000 });
        assert_eq!(back_from(Ts { day: d, ms: 0 }, 60_000), Ts { day: day(2024, 4, 30), ms: DAY_MS - 60_000 });
        assert_eq!(back_from(Ts { day: None, ms: 1000 }, 60_000), Ts { day: None, ms: 0 });
    }

    #[test]
    fn time_between_two_stamps() {
        let (d1, d2) = (day(2024, 5, 1), day(2024, 5, 2));
        assert_eq!(ts_delta(Ts { day: d1, ms: 36_000_000 }, Ts { day: d2, ms: 1_000 }), Some(50_401_000));
        assert_eq!(ts_delta(Ts { day: d2, ms: 0 }, Ts { day: d1, ms: 0 }), Some(-86_400_000));
        // Times of day: past midnight counts as the next day.
        assert_eq!(ts_delta(Ts { day: None, ms: 86_399_500 }, Ts { day: None, ms: 250 }), Some(750));
        assert_eq!(ts_delta(Ts { day: None, ms: 1_000 }, Ts { day: d1, ms: 2_000 }), None);
        assert_eq!(fmt_dur(0), "0 ms");
        assert_eq!(fmt_dur(850), "850 ms");
        assert_eq!(fmt_dur(12_345), "12.345 s");
        assert_eq!(fmt_dur(-1_500), "-1.500 s");
        assert_eq!(fmt_dur(185_000), "3 min 05 s");
        assert_eq!(fmt_dur(7_650_000), "2 h 07 min");
        assert_eq!(fmt_dur(3 * 86_400_000 + 4 * 3_600_000), "3 d 04 h");
    }

    #[test]
    fn filter_history_keeps_the_whole_filter() {
        let spec = FilterSpec { query: "ERROR".into(), exclude: "healthcheck".into(), case: true, levels: [true, true, false, false, false], ..Default::default() };
        let s = SavedQuery::of(&spec);
        assert_eq!(s.extras(), format!("− healthcheck · Aa · {} {}", Level::Error.name(), Level::Warn.name()));
        let mut back = FilterSpec { context: 3, ..Default::default() };
        assert!(!s.is_set(&back));
        s.put(&mut back);
        assert_eq!(back, FilterSpec { context: 3, ..spec.clone() });
        assert!(s.is_set(&back));
        // An entry of an earlier version knows only its text and switch: the rest stays.
        let old: SavedQuery = serde_json::from_str(r#"{"q":"timeout","regex":true}"#).unwrap();
        old.put(&mut back);
        assert_eq!(back, FilterSpec { context: 3, query: "timeout".into(), regex: true, ..spec.clone() });
        assert_eq!(old.extras(), "");
        // With and without the exclusion are two filters; the same one with other levels is one.
        let mut h = Vec::new();
        super::push_query(&mut h, s.clone());
        super::push_query(&mut h, SavedQuery { exclude: None, ..s.clone() });
        super::push_query(&mut h, SavedQuery { levels: Some([true; 5]), ..s.clone() });
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].levels, h[1].exclude.is_none()), (Some([true; 5]), true));
    }

    #[test]
    fn opens_a_gzip_log() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-gz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = b"2024-05-01 10:00:00 INFO a\n2024-05-01 10:00:01 ERROR b\n";
        // One gzip member with a stored block.
        let mut gz = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 1];
        gz.extend((text.len() as u16).to_le_bytes());
        gz.extend((!(text.len() as u16)).to_le_bytes());
        gz.extend(text);
        gz.extend(crate::tb_encode::crc32(text).to_le_bytes());
        gz.extend((text.len() as u32).to_le_bytes());
        let (good, bad) = (dir.join("app.log.1.gz"), dir.join("cut.gz"));
        std::fs::write(&good, &gz).unwrap();
        std::fs::write(&bad, &gz[..gz.len() - 12]).unwrap();
        assert!(is_gz(&good) && is_gz(&bad));
        let ctx = egui::Context::default();
        let wait = |d: &Doc| {
            for _ in 0..500 {
                if d.settled() || d.shared.index.read().unwrap().error.is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("not read in time");
        };
        let mut d = Doc::open(good.clone(), &ctx, BTreeSet::new());
        wait(&d);
        assert_eq!(d.name(), "app.log.1.gz");
        assert!(d.read != d.path && d.read.exists());
        let shared = d.shared.clone();
        let ix = shared.index.read().unwrap();
        assert!(ix.error.is_none());
        assert_eq!(ix.complete(), 2);
        assert_eq!(d.line(&ix, 1).text, "2024-05-01 10:00:01 ERROR b");
        drop(ix);
        // In use: not swept. With the tab closed it is deleted.
        sweep_unpacked();
        assert!(d.read.exists());
        let read = d.read.clone();
        drop(d);
        for _ in 0..500 {
            if !read.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!read.exists());
        let d = Doc::open(bad, &ctx, BTreeSet::new());
        wait(&d);
        assert!(d.shared.index.read().unwrap().error.is_some());
        drop(d);
        assert_eq!(std::fs::read(&good).unwrap(), gz);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_history_keeps_recent_texts_once() {
        let push_query = |h: &mut Vec<SavedQuery>, q: &str, regex: bool| super::push_query(h, SavedQuery { q: q.into(), regex, ..Default::default() });
        let mut h = Vec::new();
        push_query(&mut h, "timeout", false);
        push_query(&mut h, "user_id=\\d+", true);
        push_query(&mut h, "timeout", true);
        assert_eq!(h, vec![SavedQuery { q: "timeout".into(), regex: true, ..Default::default() }, SavedQuery { q: "user_id=\\d+".into(), regex: true, ..Default::default() }]);
        push_query(&mut h, "   ", false);
        assert_eq!(h.len(), 2, "blank text is not kept");
        push_query(&mut h, "ERROR ", false);
        assert_eq!(h[0].q, "ERROR ", "spaces are part of the filter");
        for i in 0..(MAX_QUERIES + 5) {
            push_query(&mut h, &format!("q{i}"), false);
        }
        assert_eq!(h.len(), MAX_QUERIES);
        assert_eq!(h[0].q, format!("q{}", MAX_QUERIES + 4));
        let old: Saved = serde_json::from_str(r#"{"recent":[]}"#).unwrap();
        assert!(old.queries.is_empty());
    }

    #[test]
    fn filter_worker_shows_context_lines() {
        let dir = std::env::temp_dir().join(format!("devsuite-logview-testctx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ctx.log");
        std::fs::write(&path, "INFO a\nERROR b\n  at x\n  at y\nINFO c\nINFO d\nINFO e\nERROR f\n").unwrap();
        let sh = Arc::new(Shared::new(false));
        let (p2, s2) = (path.clone(), sh.clone());
        let ti = std::thread::spawn(move || index_worker(p2, s2, egui::Context::default()));
        let s = FilterSpec { query: "ERROR".into(), context: 1, ..Default::default() };
        let cancel = Arc::new(AtomicBool::new(false));
        let out = Arc::new(Mutex::new(FilterOut::default()));
        let (p3, s3, c3, o3) = (path.clone(), sh.clone(), cancel.clone(), out.clone());
        let m = Matcher::new(&s).unwrap();
        let tf_ = std::thread::spawn(move || filter_worker(p3, s3, m, c3, o3, egui::Context::default()));
        let mut ok = false;
        for _ in 0..200 {
            let o = out.lock().unwrap();
            if o.caught_up && o.matches == vec![0, 1, 2, 6, 7] && o.hits == vec![1, 7] && o.with_context && o.tail.is_none() {
                ok = true;
                break;
            }
            drop(o);
            std::thread::sleep(Duration::from_millis(50));
        }
        let (got, hits) = { let o = out.lock().unwrap(); (o.matches.clone(), o.hits.clone()) };
        cancel.store(true, Ordering::Relaxed);
        sh.stop.store(true, Ordering::Relaxed);
        assert!(ok, "shown {got:?} hits {hits:?}");
        ti.join().unwrap();
        tf_.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_worker_shows_context_before_an_unfinished_matching_line() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("devsuite-logview-testctxtail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ctxtail.log");
        std::fs::write(&path, "INFO a\n  at x\n  at y\nERROR tail").unwrap();
        let sh = Arc::new(Shared::new(false));
        let (p2, s2) = (path.clone(), sh.clone());
        let ti = std::thread::spawn(move || index_worker(p2, s2, egui::Context::default()));
        let s = FilterSpec { query: "ERROR".into(), context: 2, ..Default::default() };
        let cancel = Arc::new(AtomicBool::new(false));
        let out = Arc::new(Mutex::new(FilterOut::default()));
        let (p3, s3, c3, o3) = (path.clone(), sh.clone(), cancel.clone(), out.clone());
        let m = Matcher::new(&s).unwrap();
        let tf_ = std::thread::spawn(move || filter_worker(p3, s3, m, c3, o3, egui::Context::default()));
        let wait = |f: &dyn Fn(&FilterOut) -> bool| {
            for _ in 0..200 {
                if f(&out.lock().unwrap()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        // The unfinished last line matches: the two lines above it come along.
        let first = wait(&|o| o.caught_up && o.matches == vec![1, 2] && o.tail == Some(3) && o.tail_hit && o.hits.is_empty());
        let state1 = { let o = out.lock().unwrap(); (o.matches.clone(), o.tail, o.provisional) };
        // Once the line is complete the same lines are shown once, plus the context after it.
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"\nINFO b\nINFO c\nINFO d\n").unwrap();
        let second = wait(&|o| o.caught_up && o.matches == vec![1, 2, 3, 4, 5] && o.hits == vec![3] && o.tail.is_none() && o.provisional == 0);
        let state2 = { let o = out.lock().unwrap(); (o.matches.clone(), o.hits.clone(), o.provisional) };
        cancel.store(true, Ordering::Relaxed);
        sh.stop.store(true, Ordering::Relaxed);
        assert!(first, "before growth {state1:?}");
        assert!(second, "after growth {state2:?}");
        ti.join().unwrap();
        tf_.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
