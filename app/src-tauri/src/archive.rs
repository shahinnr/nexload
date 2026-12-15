//! Unpacking archives with the library that Windows itself uses for them.
//!
//! `archiveint.dll` is libarchive, which Explorer and `tar.exe` are built on. On Windows
//! 11 it reads ZIP, 7z, RAR and tar; on Windows 10 some of them are missing, which is
//! reported like any other error. `tar.exe` would be simpler, but fails for names that the
//! system's code page cannot express, such as Persian ones on an English Windows.
//!
//! Archives come from strangers and the library is written in C, so this runs in a process
//! of its own: our program, started with [`ARGUMENT`]. A crash there harms no download.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::ptr::null_mut;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nexload_engine::filename;
use nexload_engine::platform::{NativePlatform, Platform};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::after::Problem;

/// Makes the program unpack an archive instead of opening a window.
pub const ARGUMENT: &str = "--unpack";

const ENDINGS: [&str; 10] = [
    ".zip", ".7z", ".rar", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tar.xz", ".txz", ".tar.zst",
];
/// Never fill the disk completely.
const SPARE_SPACE: u64 = 256 << 20;
/// How much to write before looking at the free space again.
const SPACE_CHECK: u64 = 64 << 20;

/// The name without the ending of an archive, or `None` if it is none that we unpack.
pub fn stem(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    let ending = ENDINGS
        .iter()
        .filter(|e| lower.ends_with(**e))
        .max_by_key(|e| e.len())?;
    let stem = &name[..name.len() - ending.len()];
    // One volume of several is useless without the others.
    let volume = stem.rsplit_once('.').and_then(|(_, part)| {
        part.to_ascii_lowercase()
            .strip_prefix("part")?
            .parse::<u32>()
            .ok()
    });
    (!stem.is_empty() && volume.is_none()).then_some(stem)
}

/// Unpacks into a new folder next to the archive and returns that folder.
pub async fn unpack(archive: &Path) -> Result<PathBuf, Problem> {
    let name = archive.file_name().and_then(|n| n.to_str());
    let (Some(name), Some(stem), Some(parent)) = (name, name.and_then(stem), archive.parent())
    else {
        return Err(Problem::new("archive_unsupported", "not an archive"));
    };
    let stem = filename::sanitize(stem);
    // With the full name, because "a.zip" and "a.rar" may be unpacked at the same time.
    let work = parent.join(format!("{name}.unpacking"));
    let disk = |e: io::Error| Problem::new("disk", e);
    // Left over from a time when the program was closed while unpacking.
    match std::fs::remove_dir_all(&work) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(disk(e)),
        _ => std::fs::create_dir_all(&work).map_err(disk)?,
    }
    let mut result = run_helper(archive, &work).await;
    if result.is_ok() {
        result = Err(Problem::new("disk", "no unused folder name found"));
        for number in 0..10_000 {
            let target = parent.join(match number {
                0 => stem.clone(),
                _ => format!("{stem} ({number})"),
            });
            if target.exists() {
                continue;
            }
            match std::fs::rename(&work, &target) {
                Ok(()) => return Ok(target),
                // Another archive was faster.
                Err(_) if target.exists() => continue,
                Err(e) => result = Err(disk(e)),
            }
            break;
        }
    }
    if let Err(error) = std::fs::remove_dir_all(&work) {
        tracing::warn!(%error, "cannot delete what was unpacked so far");
    }
    result.map(|()| work)
}

async fn run_helper(archive: &Path, folder: &Path) -> Result<(), Problem> {
    let internal = |e: io::Error| Problem::new("internal", e);
    let mut child = tokio::process::Command::new(std::env::current_exe().map_err(internal)?)
        .arg(ARGUMENT)
        .args([archive, folder])
        // The helper ends when this pipe closes, so it cannot outlive us.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .spawn()
        .map_err(internal)?;
    let _keep_open = child.stdin.take();
    let output = child.wait_with_output().await.map_err(internal)?;
    if output.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Err(serde_json::from_str(text.trim()).unwrap_or_else(|_| {
        Problem::new(
            "archive_damaged",
            format!("unpacking stopped ({})", output.status),
        )
    }))
}

/// What the helper process does. Returns its exit code.
pub fn main(archive: &Path, folder: &Path) -> i32 {
    std::thread::spawn(|| {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        std::process::exit(2);
    });
    let Err(problem) = extract(archive, folder) else {
        return 0;
    };
    let json = serde_json::to_string(&problem).unwrap_or_default();
    let _ = writeln!(io::stdout(), "{json}");
    1
}

type Handle = *mut c_void;

/// The functions we need, as documented by libarchive.
macro_rules! library {
    ($($name:ident: fn($($argument:ty),*) -> $result:ty;)*) => {
        #[allow(non_snake_case)]
        struct Library { $($name: unsafe extern "C" fn($($argument),*) -> $result,)* }

        impl Library {
            fn load() -> io::Result<Self> {
                let name: Vec<u16> = "archiveint.dll\0".encode_utf16().collect();
                // SAFETY: the name ends with a zero, and only the system folder is searched.
                let module = unsafe {
                    LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
                };
                if module.is_null() {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self { $($name: {
                    let symbol = concat!("archive_", stringify!($name), "\0");
                    // SAFETY: the name ends with a zero.
                    let found = unsafe { GetProcAddress(module, symbol.as_ptr()) }
                        .ok_or_else(io::Error::last_os_error)?;
                    // SAFETY: libarchive documents this signature, and its interface is
                    // stable. The module is never unloaded.
                    unsafe {
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            unsafe extern "C" fn($($argument),*) -> $result,
                        >(found)
                    }
                },)* })
            }
        }
    };
}

library! {
    read_new: fn() -> Handle;
    read_free: fn(Handle) -> c_int;
    read_support_filter_gzip: fn(Handle) -> c_int;
    read_support_filter_bzip2: fn(Handle) -> c_int;
    read_support_filter_xz: fn(Handle) -> c_int;
    read_support_filter_zstd: fn(Handle) -> c_int;
    read_support_format_zip: fn(Handle) -> c_int;
    read_support_format_7zip: fn(Handle) -> c_int;
    read_support_format_rar: fn(Handle) -> c_int;
    read_support_format_rar5: fn(Handle) -> c_int;
    read_support_format_tar: fn(Handle) -> c_int;
    read_open_filename_w: fn(Handle, *const u16, usize) -> c_int;
    read_next_header: fn(Handle, *mut Handle) -> c_int;
    read_data: fn(Handle, *mut c_void, usize) -> isize;
    read_has_encrypted_entries: fn(Handle) -> c_int;
    error_string: fn(Handle) -> *const c_char;
    entry_pathname_w: fn(Handle) -> *const u16;
    entry_pathname: fn(Handle) -> *const c_char;
    entry_filetype: fn(Handle) -> u32;
    entry_hardlink: fn(Handle) -> *const c_char;
    entry_is_encrypted: fn(Handle) -> c_int;
    entry_mtime: fn(Handle) -> i64;
    entry_mtime_is_set: fn(Handle) -> c_int;
}

const OK: c_int = 0;
const END: c_int = 1;
/// Less serious than the others: the entry can be used.
const WARNING: c_int = -20;

const REGULAR_FILE: u32 = 0o100_000;
const FOLDER: u32 = 0o040_000;

struct Reader<'a> {
    library: &'a Library,
    handle: Handle,
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and not used afterwards.
        unsafe { (self.library.read_free)(self.handle) };
    }
}

impl<'a> Reader<'a> {
    fn open(library: &'a Library, path: &Path) -> Result<Self, Problem> {
        // SAFETY: no requirements.
        let handle = unsafe { (library.read_new)() };
        if handle.is_null() {
            return Err(Problem::new("internal", "cannot create an archive reader"));
        }
        let reader = Self { library, handle };
        // Other formats are left out on purpose: some refer to files on this computer.
        let supported = [
            library.read_support_filter_gzip,
            library.read_support_filter_bzip2,
            library.read_support_filter_xz,
            library.read_support_filter_zstd,
            library.read_support_format_zip,
            library.read_support_format_7zip,
            library.read_support_format_rar,
            library.read_support_format_rar5,
            library.read_support_format_tar,
        ];
        for support in supported {
            // A missing one is noticed when opening a file that needs it.
            // SAFETY: the handle is valid.
            unsafe { support(handle) };
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path ends with a zero.
        let result = unsafe { (library.read_open_filename_w)(handle, wide.as_ptr(), 1 << 18) };
        if result != OK {
            return Err(reader.problem(false));
        }
        Ok(reader)
    }

    /// Explains the last failure. Asking about encryption before the format is known, so
    /// when opening failed, crashes the version of the library in Windows 11.
    fn problem(&self, open: bool) -> Problem {
        // SAFETY: the handle is valid; the text is copied before the next call.
        let (encrypted, text) = unsafe {
            let text = (self.library.error_string)(self.handle);
            let text = (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy());
            let encrypted = open && (self.library.read_has_encrypted_entries)(self.handle) > 0;
            (encrypted, text.unwrap_or_default().into_owned())
        };
        let kind = if encrypted {
            "archive_password"
        } else if text.contains("nrecognized") || text.contains("nsupported") {
            "archive_unsupported"
        } else {
            "archive_damaged"
        };
        Problem::new(kind, text)
    }

    fn next(&self) -> Result<Option<Entry<'_>>, Problem> {
        let mut entry = null_mut();
        // SAFETY: both pointers are valid.
        match unsafe { (self.library.read_next_header)(self.handle, &mut entry) } {
            END => Ok(None),
            OK | WARNING => Ok(Some(Entry {
                library: self.library,
                handle: entry,
            })),
            _ => Err(self.problem(true)),
        }
    }

    /// Reads content of the current entry. Returns 0 at its end.
    fn read(&self, buffer: &mut [u8]) -> Result<usize, Problem> {
        // SAFETY: the buffer is as long as stated.
        let read = unsafe {
            (self.library.read_data)(self.handle, buffer.as_mut_ptr().cast(), buffer.len())
        };
        usize::try_from(read).map_err(|_| self.problem(true))
    }
}

/// Valid until the next call of [`Reader::next`], which the borrow checker cannot see;
/// [`extract`] uses them one after the other.
struct Entry<'a> {
    library: &'a Library,
    handle: Handle,
}

impl Entry<'_> {
    fn name(&self) -> String {
        // SAFETY: the entry is valid; the strings end with a zero and are copied.
        unsafe {
            let wide = (self.library.entry_pathname_w)(self.handle);
            if !wide.is_null() {
                let length = (0..).take_while(|&i| *wide.add(i) != 0).count();
                return String::from_utf16_lossy(std::slice::from_raw_parts(wide, length));
            }
            let narrow = (self.library.entry_pathname)(self.handle);
            if narrow.is_null() {
                return String::new();
            }
            CStr::from_ptr(narrow).to_string_lossy().into_owned()
        }
    }

    fn is(&self, kind: u32) -> bool {
        // SAFETY: the entry is valid.
        unsafe { (self.library.entry_filetype)(self.handle) == kind }
    }

    fn is_link(&self) -> bool {
        // SAFETY: the entry is valid.
        unsafe { !(self.library.entry_hardlink)(self.handle).is_null() }
    }

    fn is_encrypted(&self) -> bool {
        // SAFETY: the entry is valid.
        unsafe { (self.library.entry_is_encrypted)(self.handle) > 0 }
    }

    fn modified(&self) -> Option<SystemTime> {
        // SAFETY: the entry is valid.
        let seconds = unsafe {
            if (self.library.entry_mtime_is_set)(self.handle) == 0 {
                return None;
            }
            (self.library.entry_mtime)(self.handle)
        };
        UNIX_EPOCH.checked_add(Duration::from_secs(u64::try_from(seconds).ok()?))
    }
}

fn extract(archive: &Path, folder: &Path) -> Result<(), Problem> {
    let disk = |e: io::Error| match e.kind() {
        io::ErrorKind::StorageFull => Problem::new("disk_full", e),
        _ => Problem::new("disk", e),
    };
    let library = Library::load().map_err(|e| Problem::new("archive_unsupported", e))?;
    // What comes out of a downloaded archive is as untrusted as the archive.
    let mark = File::open(with_mark(archive)).and_then(|mut file| {
        let mut mark = Vec::new();
        file.read_to_end(&mut mark)?;
        Ok(mark)
    });
    let reader = Reader::open(&library, archive)?;
    let mut buffer = vec![0; 1 << 20];
    // Small archives can contain huge files, so keep an eye on the disk.
    let mut unchecked = SPACE_CHECK;
    while let Some(entry) = reader.next()? {
        if entry.is_encrypted() {
            return Err(Problem::new("archive_password", "the archive is encrypted"));
        }
        // Links could lead out of the folder.
        if entry.is_link() || !(entry.is(REGULAR_FILE) || entry.is(FOLDER)) {
            continue;
        }
        let Some(path) = filename::safe_path(&entry.name()).map(|p| folder.join(p)) else {
            continue;
        };
        if entry.is(FOLDER) {
            std::fs::create_dir_all(&path).map_err(disk)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(disk)?;
        }
        let modified = entry.modified();
        let mut file = File::create(&path).map_err(disk)?;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            unchecked += read as u64;
            if unchecked >= SPACE_CHECK {
                unchecked = 0;
                let free = NativePlatform.free_space(folder).map_err(disk)?;
                if free < SPARE_SPACE {
                    return Err(Problem::new("disk_full", "unpacking needs more space"));
                }
            }
            file.write_all(&buffer[..read]).map_err(disk)?;
        }
        if let Some(time) = modified {
            // Not worth failing for.
            let _ = file.set_modified(time);
        }
        drop(file);
        if let Ok(mark) = &mark {
            std::fs::write(with_mark(&path), mark).map_err(disk)?;
        }
    }
    Ok(())
}

/// Where Windows keeps the note that a file came from the internet.
fn with_mark(path: &Path) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(":Zone.Identifier");
    path.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `a/b.txt` and `پوشه/سلام.txt`, as 7z and RAR 5. The second also tests other code.
    const SEVEN_ZIP: &[u8] = include_bytes!("../tests/persian.7z");
    const RAR: &[u8] = include_bytes!("../tests/persian.rar");
    /// Contains `../evil.txt`, `/abs.txt` and `C:/Windows/Temp/vela_evil.txt`.
    const HOSTILE: &[u8] = include_bytes!("../tests/hostile.zip");
    const PASSWORD: &[u8] = include_bytes!("../tests/password.zip");

    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("nexload-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("out")).unwrap();
            Self(path)
        }

        fn extract(&self, name: &str, content: &[u8]) -> Result<(), Problem> {
            let archive = self.0.join(name);
            std::fs::write(&archive, content).unwrap();
            std::fs::write(with_mark(&archive), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
            extract(&archive, &self.0.join("out"))
        }

        /// All files with `/` between folders, sorted.
        fn files(&self) -> Vec<String> {
            let mut found = Vec::new();
            let mut folders = vec![self.0.clone()];
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        folders.push(path);
                    } else {
                        let path = path.strip_prefix(&self.0).unwrap();
                        found.push(path.to_str().unwrap().replace('\\', "/"));
                    }
                }
            }
            found.sort();
            found
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn persian_names_survive() {
        for (name, content) in [("آرشیو.7z", SEVEN_ZIP), ("آرشیو.rar", RAR)] {
            let place = Place::new("persian");
            place.extract(name, content).unwrap();
            assert_eq!(place.files(), ["out/a/b.txt", "out/پوشه/سلام.txt", name]);
            let file = place.0.join("out/پوشه/سلام.txt");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "درود");
            let mark = std::fs::read_to_string(with_mark(&file)).unwrap();
            assert!(mark.contains("ZoneId=3"));
        }
    }

    #[test]
    fn nothing_leaves_the_folder() {
        let place = Place::new("hostile");
        place.extract("x.zip", HOSTILE).unwrap();
        let files = place.files();
        assert!(files.contains(&"out/evil.txt".to_owned()), "{files:?}");
        assert!(files.contains(&"out/abs.txt".to_owned()), "{files:?}");
        let outside: Vec<_> = files.iter().filter(|f| !f.starts_with("out/")).collect();
        assert_eq!(outside, ["x.zip"]);
    }

    #[test]
    fn problems_are_told_apart() {
        let kind = |content: &[u8]| Place::new("problem").extract("x.zip", content);
        assert_eq!(kind(PASSWORD).unwrap_err().kind, "archive_password");
        assert_eq!(
            kind(b"not an archive").unwrap_err().kind,
            "archive_unsupported"
        );
        for tiny in [&b""[..], b"x=1"] {
            assert_eq!(kind(tiny).unwrap_err().kind, "archive_unsupported");
        }
        let mut damaged = SEVEN_ZIP.to_vec();
        damaged[40] ^= 0xff;
        assert_eq!(kind(&damaged).unwrap_err().kind, "archive_damaged");
    }

    #[test]
    fn which_files_are_archives() {
        assert_eq!(stem("a.b.ZIP"), Some("a.b"));
        assert_eq!(stem("linux-6.1.tar.xz"), Some("linux-6.1"));
        assert_eq!(stem("فیلم.rar"), Some("فیلم"));
        for other in [
            "a.gz",
            "a.txt",
            "zip",
            ".zip",
            "film.part1.rar",
            "x.Part02.rar",
        ] {
            assert_eq!(stem(other), None, "{other}");
        }
        assert_eq!(stem("my.partner.rar"), Some("my.partner"));
    }
}
