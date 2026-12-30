//! `reach-host user`: runs as the signed-in person and serves one phone
//! connection over stdin and stdout. Requests are answered in order.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::mem::ManuallyDrop;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{bail, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use windows::core::{w, GUID, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::net::{frame, json_frame, KIND_JSON};
use crate::util::Wide;

const KIND_DATA: u8 = 30;
const CHUNK: usize = 64 * 1024;
/// The phone takes answers up to 1 MB.
const MOST: usize = 900_000;

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Ask {
    Ping,
    /// An empty path: the usual folders and the drives.
    List { #[serde(default)] path: String },
    /// `from` and `m` go on with a download that was cut off.
    Get { path: String, #[serde(default)] from: u64, #[serde(default)] m: u64 },
    /// The same `id` goes on with an upload that was cut off. -1: size unknown.
    Put { name: String, size: i64, id: String },
    Clip,
    Copy { s: String },
}

/// Something the phone explains to its owner in its own words.
#[derive(Debug)]
struct Why(&'static str);
impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Why {}

struct Line {
    from: ManuallyDrop<File>,
    to: ManuallyDrop<File>,
}

impl Line {
    fn read(&mut self) -> io::Result<(u8, Vec<u8>)> {
        let mut head = [0u8; 5];
        self.from.read_exact(&mut head)?;
        let n = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let mut body = vec![0; n.saturating_sub(1)];
        self.from.read_exact(&mut body)?;
        Ok((head[4], body))
    }
    fn say(&mut self, v: &Value) -> io::Result<()> {
        self.to.write_all(&json_frame(v))
    }
}

pub fn run(dev: Option<&str>) -> Result<()> {
    let own = |h: RawHandle| ManuallyDrop::new(unsafe { File::from_raw_handle(h) });
    let mut line = Line { from: own(io::stdin().as_raw_handle()), to: own(io::stdout().as_raw_handle()) };
    let me = User { dev: dev.map(PathBuf::from) };
    loop {
        let Ok((kind, body)) = line.read() else { return Ok(()) };
        // What is left of an upload that was already refused.
        if kind != KIND_JSON {
            continue;
        }
        let answer = match serde_json::from_slice::<Ask>(&body) {
            Ok(Ask::Ping) => Ok(Some(json!({"t": "pong"}))),
            Ok(_) if me.locked() => Err(Why("locked").into()),
            Ok(ask) => me.answer(ask, &mut line),
            Err(_) => Err(Why("unsupported").into()),
        };
        match answer {
            Ok(Some(v)) => line.say(&v)?,
            Ok(None) => {}
            Err(e) => line.say(&json!({"t": "error", "why": reason(&e)}))?,
        }
    }
}

fn reason(e: &anyhow::Error) -> &'static str {
    if let Some(w) = e.downcast_ref::<Why>() {
        return w.0;
    }
    match e.downcast_ref::<io::Error>().map(|e| (e.kind(), e.raw_os_error())) {
        Some((ErrorKind::NotFound, _)) => "gone",
        Some((ErrorKind::PermissionDenied, _)) => "refused",
        Some((ErrorKind::StorageFull, _)) => "full",
        Some((_, Some(32 | 33))) => "busy", // open in another program
        _ => "failed",
    }
}

struct User {
    /// Tests: the only folder there is, and no real clipboard.
    dev: Option<PathBuf>,
}

impl User {
    /// The PIN protects the files from whoever holds the phone as well.
    fn locked(&self) -> bool {
        if self.dev.is_some() {
            return std::env::var_os("REACH_DEV_LOCKED").is_some();
        }
        unsafe {
            let (mut p, mut n) = (PWSTR::null(), 0);
            let r = WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut p, &mut n);
            if r.is_err() || (n as usize) < size_of::<WTSINFOEXW>() {
                return true;
            }
            let flags = std::ptr::read_unaligned(p.0 as *const WTSINFOEXW).Data.WTSInfoExLevel1.SessionFlags;
            WTSFreeMemory(p.0 as *mut _);
            flags as u32 != WTS_SESSIONSTATE_UNLOCK
        }
    }

    fn answer(&self, ask: Ask, line: &mut Line) -> Result<Option<Value>> {
        Ok(Some(match ask {
            Ask::Ping => json!({"t": "pong"}),
            Ask::List { path } if path.is_empty() => self.roots(),
            Ask::List { path } => list(&self.allowed(&path)?)?,
            Ask::Get { path, from, m } => {
                get(&self.allowed(&path)?, from, m, line)?;
                return Ok(None);
            }
            Ask::Put { name, size, id } => {
                let dir = match &self.dev {
                    Some(d) => d.clone(),
                    None => known(&FOLDERID_Downloads).ok_or(Why("gone"))?,
                };
                return put(&dir, &name, size, &id, line);
            }
            Ask::Clip => {
                let s = match &self.dev {
                    Some(d) => fs::read_to_string(d.with_extension("clip")).ok(),
                    None => clipboard()?,
                };
                let s = s.filter(|s| !s.is_empty()).ok_or(Why("empty"))?;
                if s.len() > MOST / 2 {
                    return Err(Why("big").into());
                }
                json!({"t": "clip", "s": s.replace("\r\n", "\n")})
            }
            Ask::Copy { s } => {
                let s = s.replace("\r\n", "\n").replace('\n', "\r\n");
                match &self.dev {
                    Some(d) => fs::write(d.with_extension("clip"), s)?,
                    None => copy(&s)?,
                }
                json!({"t": "done"})
            }
        }))
    }

    fn allowed(&self, path: &str) -> Result<PathBuf> {
        let p = PathBuf::from(path);
        if !p.is_absolute() {
            return Err(Why("gone").into());
        }
        if let Some(d) = &self.dev {
            if !fs::canonicalize(&p)?.starts_with(fs::canonicalize(d)?) {
                return Err(Why("refused").into());
            }
        }
        Ok(p)
    }

    fn roots(&self) -> Value {
        let mut out = Vec::new();
        let mut add = |n: &str, p: String| out.push(json!({"n": n, "p": p, "d": true}));
        if let Some(d) = &self.dev {
            add("Test", d.display().to_string());
            return json!({"t": "list", "items": out});
        }
        for (n, id) in [
            ("Desktop", FOLDERID_Desktop),
            ("Downloads", FOLDERID_Downloads),
            ("Documents", FOLDERID_Documents),
            ("Pictures", FOLDERID_Pictures),
            ("Videos", FOLDERID_Videos),
            ("Music", FOLDERID_Music),
        ] {
            if let Some(p) = known(&id).filter(|p| p.is_dir()) {
                add(n, p.display().to_string());
            }
        }
        let drives = unsafe { GetLogicalDrives() };
        for i in (0..26).filter(|i| drives >> i & 1 == 1) {
            let letter = (b'A' + i as u8) as char;
            let root = format!("{letter}:\\");
            // An empty card reader is a drive too, but there is nothing in it.
            let mut label = [0u16; 64];
            let there = unsafe {
                GetVolumeInformationW(Wide::new(&root).ptr(), Some(&mut label), None, None, None, None)
            };
            if there.is_ok() {
                let end = label.iter().position(|c| *c == 0).unwrap_or(0);
                let label = String::from_utf16_lossy(&label[..end]);
                let label = if label.is_empty() { "Drive".into() } else { label };
                add(&format!("{label} ({letter}:)"), root);
            }
        }
        json!({"t": "list", "items": out})
    }
}

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn seconds(m: &fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

fn list(dir: &Path) -> Result<Value> {
    let mut all = Vec::new();
    for e in fs::read_dir(dir)? {
        let Ok(e) = e else { continue };
        // Comes with the listing on Windows, so this does not open every file.
        let (Ok(m), Ok(name)) = (e.metadata(), e.file_name().into_string()) else { continue };
        let hidden = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
        if m.file_attributes() & hidden != 0 || ours(&name) {
            continue;
        }
        all.push((!m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0, name.to_lowercase(), name, m));
    }
    all.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let (mut items, mut size, total) = (Vec::new(), 0, all.len());
    for (file, _, n, m) in all {
        size += n.len() * 2 + 60;
        if size > MOST {
            break;
        }
        items.push(if file { json!({"n": n, "s": m.len(), "m": seconds(&m)}) } else { json!({"n": n, "d": true}) });
    }
    let more = total - items.len();
    Ok(json!({"t": "list", "items": items, "more": more}))
}

fn get(path: &Path, from: u64, m: u64, line: &mut Line) -> Result<()> {
    let mut f = File::open(path)?;
    let meta = f.metadata()?;
    if meta.is_dir() {
        return Err(Why("gone").into());
    }
    let (size, time) = (meta.len(), seconds(&meta));
    // Half of an old version and half of a new one would be worse than nothing.
    if from > 0 && (m != time || from > size) {
        return Err(Why("changed").into());
    }
    f.seek(SeekFrom::Start(from))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    line.say(&json!({"t": "file", "name": name, "size": size, "m": time}))?;
    let mut left = size - from;
    let mut buf = vec![0u8; CHUNK];
    while left > 0 {
        let want = left.min(CHUNK as u64) as usize;
        let n = f.read(&mut buf[..want])?;
        if n == 0 {
            return Err(Why("changed").into());
        }
        line.to.write_all(&frame(KIND_DATA, &[&buf[..n]]))?;
        left -= n as u64;
    }
    line.say(&json!({"t": "end"}))?;
    Ok(())
}

fn part_name(id: &str) -> Result<String> {
    if !(8..=64).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("bad id");
    }
    Ok(format!("reach-{id}.part"))
}

/// Opens the part so that nobody else can write to it. After the network hung, the
/// helper of the lost connection may still have it, and what waited in the network
/// still arrives there. The agent ends such a connection after 40 seconds of silence.
fn alone(part: &Path, line: &mut Line) -> Result<File> {
    let since = std::time::Instant::now();
    let mut told = 0;
    loop {
        let f = OpenOptions::new().create(true).append(true).share_mode(FILE_SHARE_READ.0).open(part);
        match f {
            Err(e) if e.raw_os_error() == Some(32) => {}
            f => return Ok(f?),
        }
        std::thread::sleep(Duration::from_millis(200));
        if since.elapsed() > Duration::from_secs(30) {
            // Not an answer the phone would give up on: it calls again.
            std::process::exit(1);
        }
        if since.elapsed().as_secs() / 5 > told {
            told += 1;
            line.say(&json!({"t": "pong"}))?;
        }
    }
}

fn put(dir: &Path, name: &str, size: i64, id: &str, line: &mut Line) -> Result<Option<Value>> {
    let part = dir.join(part_name(id)?);
    clean(dir);
    let mut f = alone(&part, line)?;
    let mut have = f.metadata()?.len();
    if size >= 0 && have > size as u64 {
        f.set_len(0)?;
        have = 0;
    }
    line.say(&json!({"t": "ready", "have": have}))?;
    loop {
        // Cut off: the part stays, and the phone goes on with it later.
        let (kind, body) = line.read()?;
        if kind == KIND_DATA {
            if let Err(e) = f.write_all(&body) {
                drop(f);
                let _ = fs::remove_file(&part);
                return Err(e.into());
            }
            have += body.len() as u64;
            continue;
        }
        let m: Value = serde_json::from_slice(&body)?;
        match m["t"].as_str() {
            Some("ping") => line.say(&json!({"t": "pong"}))?,
            Some("end") => {
                // A slow disk may need a while for a big file: the phone must not think
                // the PC is gone.
                std::thread::scope(|t| {
                    let sync = t.spawn(|| f.sync_all());
                    let since = std::time::Instant::now();
                    let mut told = 0;
                    while !sync.is_finished() {
                        std::thread::sleep(Duration::from_millis(5));
                        if since.elapsed().as_secs() / 5 > told {
                            told += 1;
                            line.say(&json!({"t": "pong"}))?;
                        }
                    }
                    sync.join().map_err(|_| io::Error::other("sync"))?
                })?;
                drop(f);
                let real = fs::metadata(&part)?.len();
                if m["size"].as_u64() != Some(have) || real != have {
                    let _ = fs::remove_file(&part);
                    return Err(Why("changed").into());
                }
                return Ok(Some(json!({"t": "saved", "name": settle(&part, dir, &safe(name))?})));
            }
            // The phone's owner changed their mind.
            Some("drop") => {
                drop(f);
                let _ = fs::remove_file(&part);
                return Ok(Some(json!({"t": "dropped"})));
            }
            _ => {}
        }
    }
}

/// Half a file that is still on its way from a phone.
fn ours(name: &str) -> bool {
    name.strip_prefix("reach-").and_then(|n| n.strip_suffix(".part")).is_some_and(|id| part_name(id).is_ok())
}

/// Parts nobody came back for.
fn clean(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let ours = ours(&e.file_name().to_string_lossy());
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if ours && old.is_some_and(|t| t > Duration::from_secs(2 * 24 * 3600)) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Gives the finished file its name, or "name (1)", without ever replacing one.
fn settle(part: &Path, dir: &Path, name: &str) -> Result<String> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let from = Wide::new(&part.display().to_string());
    for n in 0..10_000 {
        let try_name = if n == 0 { name.to_string() } else { format!("{stem} ({n}){ext}") };
        let to = Wide::new(&dir.join(&try_name).display().to_string());
        match unsafe { MoveFileExW(from.ptr(), to.ptr(), MOVE_FILE_FLAGS(0)) } {
            Ok(()) => return Ok(try_name),
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() || e.code() == ERROR_FILE_EXISTS.to_hresult() => {}
            Err(_) => return Err(io::Error::last_os_error().into()),
        }
    }
    Err(Why("failed").into())
}

/// A name from the phone that can only become a plain file in the folder.
fn safe(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String =
        last.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let mut clean = clean.trim_start().trim_end_matches(['.', ' ']).to_string();
    if clean.chars().count() > 150 {
        let ext: String = match clean.rfind('.') {
            Some(i) if clean.len() - i <= 12 => clean[i..].into(),
            _ => String::new(),
        };
        clean = clean.chars().take(150 - ext.chars().count()).collect::<String>().trim_end().to_string() + &ext;
    }
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|d| d.chars().count() == 1 && !d.starts_with('0'));
    if clean.is_empty() {
        "file".into()
    } else if ["CON", "PRN", "AUX", "NUL"].contains(&&*stem) || numbered("COM") || numbered("LPT") {
        format!("_{clean}")
    } else {
        clean
    }
}

struct Clipboard(HWND);

impl Clipboard {
    fn open() -> Result<Self> {
        unsafe {
            // Windows wants an owner window for what is put there.
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None,
            )?;
            for _ in 0..20 {
                if OpenClipboard(Some(h)).is_ok() {
                    return Ok(Clipboard(h));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = DestroyWindow(h);
            Err(Why("busy").into())
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
            let _ = DestroyWindow(self.0);
        }
    }
}

fn clipboard() -> Result<Option<String>> {
    let _open = Clipboard::open()?;
    unsafe {
        let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) else { return Ok(None) };
        let g = HGLOBAL(h.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return Ok(None);
        }
        let all = std::slice::from_raw_parts(p, GlobalSize(g) / 2);
        let end = all.iter().position(|c| *c == 0).unwrap_or(all.len());
        let s = String::from_utf16_lossy(&all[..end]);
        let _ = GlobalUnlock(g);
        Ok(Some(s))
    }
}

fn copy(s: &str) -> Result<()> {
    let text: Vec<u16> = s.encode_utf16().chain([0]).collect();
    let _open = Clipboard::open()?;
    unsafe {
        EmptyClipboard()?;
        let g = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
        std::ptr::copy_nonoverlapping(text.as_ptr(), GlobalLock(g) as *mut u16, text.len());
        let _ = GlobalUnlock(g);
        // From here on it belongs to Windows.
        SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(g.0)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_the_phone_are_harmless() {
        for (from, to) in [
            ("صورة العيد.jpg", "صورة العيد.jpg"),
            ("../../Windows/evil.exe", "evil.exe"),
            ("..\\..\\x", "x"),
            ("C:\\a\\b.txt", "b.txt"),
            ("a:b?.txt", "a_b_.txt"),
            ("..", "file"),
            ("", "file"),
            ("name. . ", "name"),
            ("nul.txt", "_nul.txt"),
            ("COM1", "_COM1"),
            ("COM10.txt", "COM10.txt"),
            (".bashrc", ".bashrc"),
        ] {
            assert_eq!(safe(from), to, "{from}");
        }
        let long = safe(&("ص".repeat(400) + ".jpeg"));
        assert!(long.chars().count() == 150 && long.ends_with(".jpeg"));
    }

    /// On a window station of its own, which has its own clipboard: the real one
    /// is not touched. Run alone, because it moves the whole process there.
    #[test]
    #[ignore]
    fn clipboard_text_survives() {
        use windows::Win32::System::StationsAndDesktops::*;
        unsafe {
            let before = GetClipboardSequenceNumber();
            let station = CreateWindowStationW(None, 0, 0x37F, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            let desk = CreateDesktopW(w!("test"), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1000_0000, None).unwrap();
            SetThreadDesktop(desk).unwrap();
            assert_ne!(GetClipboardSequenceNumber(), before, "must not be the real clipboard");
        }
        assert_eq!(clipboard().unwrap(), None);
        for text in ["أهلاً\r\nسطر 😀", "x", &"ص".repeat(100_000)] {
            copy(text).unwrap();
            assert_eq!(clipboard().unwrap().as_deref(), Some(text));
        }
    }

    #[test]
    fn part_names_cannot_leave_the_folder() {
        assert!(part_name("0123456789abcdef").is_ok());
        assert!(part_name("../../../etc").is_err());
        assert!(part_name("").is_err());
    }
}
