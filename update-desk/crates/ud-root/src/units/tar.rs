//! A small, bounded reader of the tar stream `dpkg-deb --fsys-tarfile`
//! writes (PLAN Task 27 Part C1, **designer's call**): nothing is extracted
//! to disk, and only the entries the unit check asks for are kept.
//!
//! It reads POSIX ustar (`ustar\0` `00`, with its name prefix) and GNU tar
//! (`ustar  \0`, with `L` and `K` long names, which `dpkg-deb` writes), and
//! pax `x` headers for `path`, `linkpath` and `size`. It refuses, so that the
//! whole package is refused: a header with a bad checksum or another magic;
//! a device, FIFO, contiguous, sparse, volume or multi-volume entry, a pax
//! global header and any other type; a name that is absolute, has a `..` or
//! `.` component (other than one leading `./`) or an empty one, or holds a
//! control character or is not UTF-8; a long name or pax header over its
//! cap; more than [`Limits::entries`] entries or [`Limits::bytes`] bytes
//! (a size is checked against what is left before it is rounded, with
//! checked arithmetic); the same normalised path twice (**designer's
//! call**, review P150-C3: an archive's later entry would replace the
//! earlier one); a truncated stream, a long name or pax header (a size
//! alone included) with no entry after it; and anything but zeros after
//! the end of the archive.
//! Hard links are always reported (the check refuses one that touches a
//! unit path); whether other entries and their contents are kept is the
//! caller's choice ([`Keep`]).

use std::io::Read;

const BLOCK: usize = 512;

/// The caps of one stream (**designer's calls**, see [`Limits::DEB`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub bytes: u64,
    pub entries: u64,
    pub kept: usize,
    /// Bytes of kept contents, all entries together.
    pub content: usize,
    pub name: usize,
    pub pax: usize,
}

impl Limits {
    /// A package: 8 GiB, a million entries, 100 000 kept with 32 MiB of
    /// kept contents, 4 KiB names and 64 KiB pax headers.
    pub(crate) const DEB: Limits = Limits {
        bytes: 8 << 30,
        entries: 1_000_000,
        kept: 100_000,
        content: 32 << 20,
        name: 4096,
        pax: 64 * 1024,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    File,
    Dir,
    Symlink,
    HardLink,
}

/// What the caller wants of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    Skip,
    /// Its name, kind and link target.
    Name,
    /// Also its contents, up to this many bytes; a larger file is kept as
    /// [`Data::TooLarge`].
    Content(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Data {
    None,
    Bytes(Vec<u8>),
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Absolute, normalised: `/usr/lib/systemd/system/demo.service`.
    pub path: String,
    pub kind: Kind,
    /// A symbolic link's target as written; a hard link's, normalised.
    pub link: Option<String>,
    pub data: Data,
    /// The owner as the archive records it: the numeric uid and the user
    /// name (`uname`, which dpkg resolves first), each as pax overrides it
    /// (review P153-C2).
    pub uid: u64,
    pub uname: String,
    /// The permission bits the header records (`0o7777`; pax defines no
    /// `mode` key).
    pub mode: u32,
}

impl Entry {
    /// Owned by root however dpkg resolves it: uid 0, and a user name that
    /// is `root` or empty (**designer's call**: both must agree, though
    /// dpkg would take the name alone).
    pub(crate) fn root_owned(&self) -> bool {
        self.uid == 0 && (self.uname.is_empty() || self.uname == "root")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TarError {
    Io,
    Truncated,
    Checksum,
    Magic,
    Field,
    OddEntry,
    BadName,
    TooLarge,
    TooMany,
    Trailing,
    /// The same normalised path twice.
    Duplicate,
}

/// The absolute form of an archive name: one leading `./` dropped, a
/// trailing `/` dropped; `None` for the root itself; an error for anything
/// else odd.
pub(crate) fn normalise(name: &str) -> Result<Option<String>, TarError> {
    if name.starts_with('/') || name.chars().any(char::is_control) {
        return Err(TarError::BadName);
    }
    let rest = name.strip_prefix("./").unwrap_or(name);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() || rest == "." {
        return Ok(None);
    }
    if rest
        .split('/')
        .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(TarError::BadName);
    }
    Ok(Some(format!("/{rest}")))
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> Result<bool, TarError> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => {
                return if got == 0 {
                    Ok(false)
                } else {
                    Err(TarError::Truncated)
                };
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(TarError::Io),
        }
    }
    Ok(true)
}

/// A numeric field: octal digits, optionally space-led and NUL- or
/// space-terminated, or GNU base-256 (high bit set).
fn number(f: &[u8]) -> Result<u64, TarError> {
    if f.first().is_some_and(|b| b & 0x80 != 0) {
        if f[0] != 0x80 {
            return Err(TarError::Field);
        }
        let mut v: u64 = 0;
        for &b in &f[1..] {
            v = v
                .checked_mul(256)
                .and_then(|v| v.checked_add(u64::from(b)))
                .ok_or(TarError::Field)?;
        }
        return Ok(v);
    }
    let s: Vec<u8> = f
        .iter()
        .copied()
        .skip_while(|&b| b == b' ')
        .take_while(|&b| b != 0 && b != b' ')
        .collect();
    if s.is_empty() {
        return Ok(0);
    }
    let s = std::str::from_utf8(&s).map_err(|_| TarError::Field)?;
    u64::from_str_radix(s, 8).map_err(|_| TarError::Field)
}

fn cstr(f: &[u8]) -> Result<String, TarError> {
    let end = f.iter().position(|&b| b == 0).unwrap_or(f.len());
    String::from_utf8(f[..end].to_vec()).map_err(|_| TarError::BadName)
}

/// The checksum: the header's bytes summed with its own field as spaces,
/// unsigned or (as old tars wrote it) signed.
fn checksum_ok(h: &[u8; BLOCK]) -> Result<bool, TarError> {
    let want = number(&h[148..156])?;
    let mut unsigned: u64 = 0;
    let mut signed: i64 = 0;
    for (i, &b) in h.iter().enumerate() {
        let b = if (148..156).contains(&i) { b' ' } else { b };
        unsigned += u64::from(b);
        signed += i64::from(b as i8);
    }
    Ok(want == unsigned || i64::try_from(want).is_ok_and(|w| w == signed))
}

/// Reads exactly `n` bytes of entry data and its padding, keeping at most
/// `keep` of them.
fn data(
    r: &mut impl Read,
    n: u64,
    keep: Option<usize>,
    used: &mut u64,
    lim: &Limits,
) -> Result<Option<Vec<u8>>, TarError> {
    // Refused against what is left of the budget before any rounding, and
    // with checked arithmetic, so no size near `u64::MAX` can wrap (review
    // P150-C5).
    let left_budget = lim.bytes.checked_sub(*used).ok_or(TarError::TooLarge)?;
    if n > left_budget {
        return Err(TarError::TooLarge);
    }
    let padded =
        n.checked_add(BLOCK as u64 - 1).ok_or(TarError::TooLarge)? / BLOCK as u64 * BLOCK as u64;
    *used = used.checked_add(padded).ok_or(TarError::TooLarge)?;
    if *used > lim.bytes {
        return Err(TarError::TooLarge);
    }
    let mut kept = keep.and_then(|k| (n <= k as u64).then(|| Vec::with_capacity(n as usize)));
    let mut left = padded;
    let mut buf = [0u8; 8192];
    let mut pos: u64 = 0;
    while left > 0 {
        let take = left.min(buf.len() as u64) as usize;
        if !read_full(r, &mut buf[..take])? {
            return Err(TarError::Truncated);
        }
        if let Some(v) = kept.as_mut() {
            let real = n.saturating_sub(pos).min(take as u64) as usize;
            v.extend_from_slice(&buf[..real]);
        }
        pos += take as u64;
        left -= take as u64;
    }
    Ok(kept)
}

/// pax `x` records: `<len> <key>=<value>\n`, each length counting the
/// whole record.
fn pax(b: &[u8]) -> Result<Vec<(String, String)>, TarError> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let sp = b[i..]
            .iter()
            .position(|&c| c == b' ')
            .ok_or(TarError::Field)?;
        let len: usize = std::str::from_utf8(&b[i..i + sp])
            .ok()
            .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
            .ok_or(TarError::Field)?;
        let rec = b
            .get(i..i.checked_add(len).ok_or(TarError::Field)?)
            .ok_or(TarError::Field)?;
        let body = rec
            .get(sp + 1..)
            .and_then(|r| r.strip_suffix(b"\n"))
            .ok_or(TarError::Field)?;
        let eq = body
            .iter()
            .position(|&c| c == b'=')
            .ok_or(TarError::Field)?;
        let k = String::from_utf8(body[..eq].to_vec()).map_err(|_| TarError::Field)?;
        let v = String::from_utf8(body[eq + 1..].to_vec()).map_err(|_| TarError::BadName)?;
        out.push((k, v));
        i += len;
    }
    Ok(out)
}

/// Reads the whole stream; `want` decides, by normalised path and kind,
/// what is kept of each entry. Hard links are kept whatever it says.
pub(crate) fn read(
    r: &mut impl Read,
    lim: &Limits,
    mut want: impl FnMut(&str, Kind) -> Keep,
) -> Result<Vec<Entry>, TarError> {
    let mut out = Vec::new();
    let mut used: u64 = 0;
    let mut entries: u64 = 0;
    let mut content: usize = 0;
    // Every normalised path seen, as a keyed 64-bit hash (8 bytes an entry,
    // however long the name): a path twice refuses the archive (review
    // P150-C3). A collision can only refuse an archive, never accept one.
    let hasher = std::collections::hash_map::RandomState::new();
    let mut paths: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut long_name: Option<String> = None;
    let mut long_link: Option<String> = None;
    let mut pax_path: Option<String> = None;
    let mut pax_link: Option<String> = None;
    let mut pax_size: Option<u64> = None;
    let mut pax_uid: Option<u64> = None;
    let mut pax_uname: Option<String> = None;
    let mut h = [0u8; BLOCK];
    loop {
        if !read_full(r, &mut h)? {
            return Err(TarError::Truncated);
        }
        used = used.checked_add(BLOCK as u64).ok_or(TarError::TooLarge)?;
        if used > lim.bytes {
            return Err(TarError::TooLarge);
        }
        if h.iter().all(|&b| b == 0) {
            break;
        }
        entries += 1;
        if entries > lim.entries {
            return Err(TarError::TooMany);
        }
        if !checksum_ok(&h)? {
            return Err(TarError::Checksum);
        }
        let posix = &h[257..265] == b"ustar\x0000";
        let gnu = &h[257..265] == b"ustar  \x00";
        if !posix && !gnu {
            return Err(TarError::Magic);
        }
        let size = number(&h[124..136])?;
        let flag = h[156];
        match flag {
            b'L' | b'K' | b'x' => {
                let cap = if flag == b'x' { lim.pax } else { lim.name };
                if size > cap as u64 {
                    return Err(TarError::TooLarge);
                }
                let body = data(r, size, Some(cap), &mut used, lim)?.ok_or(TarError::TooLarge)?;
                match flag {
                    b'L' => long_name = Some(cstr(&body)?),
                    b'K' => long_link = Some(cstr(&body)?),
                    _ => {
                        for (k, v) in pax(&body)? {
                            match k.as_str() {
                                "path" => pax_path = Some(v),
                                "linkpath" => pax_link = Some(v),
                                "size" => {
                                    pax_size = Some(
                                        v.parse()
                                            .ok()
                                            .filter(|_| v.bytes().all(|c| c.is_ascii_digit()))
                                            .ok_or(TarError::Field)?,
                                    );
                                }
                                "uid" => {
                                    pax_uid = Some(
                                        v.parse()
                                            .ok()
                                            .filter(|_| v.bytes().all(|c| c.is_ascii_digit()))
                                            .ok_or(TarError::Field)?,
                                    );
                                }
                                "uname" => pax_uname = Some(v),
                                k if k.starts_with("GNU.sparse") => return Err(TarError::OddEntry),
                                _ => {}
                            }
                        }
                    }
                }
                continue;
            }
            _ => {}
        }
        let kind = match flag {
            b'0' | 0 => Kind::File,
            b'1' => Kind::HardLink,
            b'2' => Kind::Symlink,
            b'5' => Kind::Dir,
            _ => return Err(TarError::OddEntry),
        };
        let size = pax_size.take().unwrap_or(size);
        let uid = match pax_uid.take() {
            Some(u) => u,
            None => number(&h[108..116])?,
        };
        let uname = match pax_uname.take() {
            Some(u) => u,
            None => cstr(&h[265..297])?,
        };
        let mode = (number(&h[100..108])? & 0o7777) as u32;
        let raw_name = match (pax_path.take(), long_name.take()) {
            (Some(p), _) => p,
            (None, Some(l)) => l,
            (None, None) => {
                let base = cstr(&h[0..100])?;
                let prefix = if posix {
                    cstr(&h[345..500])?
                } else {
                    String::new()
                };
                if prefix.is_empty() {
                    base
                } else {
                    format!("{prefix}/{base}")
                }
            }
        };
        let raw_link = match (pax_link.take(), long_link.take()) {
            (Some(p), _) => p,
            (None, Some(l)) => l,
            (None, None) => cstr(&h[157..257])?,
        };
        if raw_name.len() > lim.name || raw_link.len() > lim.name {
            return Err(TarError::TooLarge);
        }
        let path = normalise(&raw_name)?;
        if let Some(p) = &path {
            use std::hash::BuildHasher;
            if !paths.insert(hasher.hash_one(p)) {
                return Err(TarError::Duplicate);
            }
        }
        let link = match kind {
            Kind::Symlink => {
                if raw_link.is_empty() || raw_link.chars().any(char::is_control) {
                    return Err(TarError::BadName);
                }
                Some(raw_link)
            }
            Kind::HardLink => Some(normalise(&raw_link)?.ok_or(TarError::BadName)?),
            _ => None,
        };
        // Links and directories carry no data.
        let size = if matches!(kind, Kind::File) { size } else { 0 };
        let keep = match (&path, kind) {
            (None, _) => Keep::Skip,
            (Some(_), Kind::HardLink) => Keep::Name,
            (Some(p), k) => want(p, k),
        };
        let bytes = data(
            r,
            size,
            match keep {
                Keep::Content(c) => Some(c),
                _ => None,
            },
            &mut used,
            lim,
        )?;
        if let (Some(path), true) = (path, keep != Keep::Skip) {
            if out.len() >= lim.kept {
                return Err(TarError::TooMany);
            }
            let data = match (keep, bytes) {
                (Keep::Content(_), Some(b)) => {
                    content += b.len();
                    if content > lim.content {
                        return Err(TarError::TooLarge);
                    }
                    Data::Bytes(b)
                }
                (Keep::Content(_), None) => Data::TooLarge,
                _ => Data::None,
            };
            out.push(Entry {
                path,
                kind,
                link,
                data,
                uid,
                uname,
                mode,
            });
        }
    }
    // After the first zero block, only zeros (the second end block and the
    // record's padding) may follow.
    let mut buf = [0u8; 8192];
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                used = used.checked_add(n as u64).ok_or(TarError::TooLarge)?;
                if used > lim.bytes {
                    return Err(TarError::TooLarge);
                }
                if buf[..n].iter().any(|&b| b != 0) {
                    return Err(TarError::Trailing);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(TarError::Io),
        }
    }
    // A long name, link or pax header with no entry after it, a pax size
    // included.
    if long_name.is_some()
        || long_link.is_some()
        || pax_path.is_some()
        || pax_link.is_some()
        || pax_size.is_some()
        || pax_uid.is_some()
        || pax_uname.is_some()
    {
        return Err(TarError::Truncated);
    }
    Ok(out)
}

/// A minimal tar writer for tests: POSIX ustar, or GNU with `L` long names.
#[cfg(test)]
pub(crate) mod write {
    pub enum E<'a> {
        File(&'a str, &'a [u8]),
        Dir(&'a str),
        Symlink(&'a str, &'a str),
        HardLink(&'a str, &'a str),
        Raw(u8, &'a str, &'a [u8]),
    }

    fn header(name: &str, flag: u8, size: usize, link: &str, gnu: bool) -> [u8; 512] {
        let mut h = [0u8; 512];
        h[..name.len().min(100)].copy_from_slice(&name.as_bytes()[..name.len().min(100)]);
        h[100..108].copy_from_slice(b"0000644\0");
        h[108..116].copy_from_slice(b"0000000\0");
        h[116..124].copy_from_slice(b"0000000\0");
        h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[156] = flag;
        h[157..157 + link.len().min(100)].copy_from_slice(&link.as_bytes()[..link.len().min(100)]);
        h[257..265].copy_from_slice(if gnu { b"ustar  \0" } else { b"ustar\x0000" });
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h
    }

    fn push(out: &mut Vec<u8>, name: &str, flag: u8, data: &[u8], link: &str, gnu: bool) {
        if gnu && name.len() > 99 {
            let mut long = name.as_bytes().to_vec();
            long.push(0);
            push(out, "././@LongLink", b'L', &long, "", true);
        }
        out.extend_from_slice(&header(name, flag, data.len(), link, gnu));
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }

    /// A header whose size field is `size` exactly (octal or base-256),
    /// its checksum right.
    pub fn sized(name: &str, flag: u8, size: [u8; 12]) -> [u8; 512] {
        let mut h = header(name, flag, 0, "", true);
        h[124..136].copy_from_slice(&size);
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h
    }

    pub fn tar(entries: &[E<'_>], gnu: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for e in entries {
            match e {
                E::File(n, d) => push(&mut out, n, b'0', d, "", gnu),
                E::Dir(n) => push(&mut out, n, b'5', b"", "", gnu),
                E::Symlink(n, t) => push(&mut out, n, b'2', b"", t, gnu),
                E::HardLink(n, t) => push(&mut out, n, b'1', b"", t, gnu),
                E::Raw(f, n, d) => push(&mut out, n, *f, d, "", gnu),
            }
        }
        out.extend_from_slice(&[0u8; 1024]);
        out.resize(out.len().div_ceil(10240) * 10240, 0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::write::{E, tar};
    use super::*;

    fn all(b: &[u8]) -> Result<Vec<Entry>, TarError> {
        read(&mut &b[..], &Limits::DEB, |_, k| {
            if k == Kind::File {
                Keep::Content(64)
            } else {
                Keep::Name
            }
        })
    }

    #[test]
    fn reads_files_dirs_links_in_both_formats() {
        for gnu in [false, true] {
            let long = format!("./usr/lib/systemd/system/{}.service", "a".repeat(120));
            let t = tar(
                &[
                    E::Dir("./"),
                    E::Dir("./usr/"),
                    E::File("./usr/lib/systemd/system/demo.service", b"[Unit]\n"),
                    E::Symlink("./usr/lib/systemd/system/alias.service", "demo.service"),
                    E::HardLink("./usr/bin/b", "./usr/bin/a"),
                    E::File(&long, b"x"),
                ][..if gnu { 6 } else { 5 }],
                gnu,
            );
            let got = all(&t).unwrap();
            assert_eq!(got[0].path, "/usr");
            assert_eq!(got[0].kind, Kind::Dir);
            assert_eq!(got[1].path, "/usr/lib/systemd/system/demo.service");
            assert_eq!(got[1].data, Data::Bytes(b"[Unit]\n".to_vec()));
            assert_eq!(got[2].link.as_deref(), Some("demo.service"));
            assert_eq!(
                (got[3].kind, got[3].link.as_deref()),
                (Kind::HardLink, Some("/usr/bin/a"))
            );
            if gnu {
                assert_eq!(got[4].path, long.trim_start_matches('.'));
            }
        }
    }

    #[test]
    fn pax_path_and_size() {
        let rec = |k: &str, v: &str| {
            let body = format!(" {k}={v}\n");
            let mut n = body.len() + 1;
            if (n.to_string() + &body).len() != n {
                n += 1;
            }
            format!("{n}{body}")
        };
        let hdr = rec("path", "usr/lib/systemd/system/long-pax.service");
        let t = tar(
            &[
                E::Raw(b'x', "PaxHeader", hdr.as_bytes()),
                E::File("ignored", b"[Unit]\n"),
            ],
            false,
        );
        let got = all(&t).unwrap();
        assert_eq!(got[0].path, "/usr/lib/systemd/system/long-pax.service");
        // A global header and a sparse file are entries the reader does not
        // take; a record whose length is not its own is a bad field.
        for (bad, want) in [
            (E::Raw(b'g', "global", b"9 a=bcd\n"), TarError::OddEntry),
            (
                E::Raw(b'x', "pax", b"20 GNU.sparse.map=1\n"),
                TarError::OddEntry,
            ),
            (E::Raw(b'x', "pax", b"99 path=x\n"), TarError::Field),
        ] {
            assert_eq!(all(&tar(&[bad, E::File("f", b"")], false)), Err(want));
        }
    }

    #[test]
    fn odd_entries_refused() {
        for flag in *b"3467SVMNZ" {
            let t = tar(&[E::Raw(flag, "./dev/thing", b"")], false);
            assert_eq!(all(&t), Err(TarError::OddEntry), "{}", flag as char);
        }
    }

    #[test]
    fn traversal_and_absolute_names_refused() {
        for name in [
            "/etc/passwd",
            "../etc/passwd",
            "./usr/../../etc",
            "usr//lib",
            "usr/./lib",
            "./usr/lib/\u{1}x",
        ] {
            let t = tar(&[E::File(name, b"")], false);
            assert_eq!(all(&t), Err(TarError::BadName), "{name}");
        }
        let t = tar(&[E::HardLink("./usr/a", "../etc/shadow")], false);
        assert_eq!(all(&t), Err(TarError::BadName));
        assert_eq!(normalise("./").unwrap(), None);
        assert_eq!(normalise("usr/").unwrap().as_deref(), Some("/usr"));
    }

    #[test]
    fn damaged_streams_refused() {
        let good = tar(&[E::File("./a", b"hello")], false);
        assert!(all(&good).is_ok());
        let mut bad = good.clone();
        bad[0] ^= 1;
        assert_eq!(all(&bad), Err(TarError::Checksum));
        let mut magic = tar(&[E::File("./a", b"hello")], false);
        magic[257] = b'x';
        // The checksum covers the magic: recompute it.
        magic[148..156].copy_from_slice(b"        ");
        let sum: u32 = magic[..512].iter().map(|&b| u32::from(b)).sum();
        magic[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        assert_eq!(all(&magic), Err(TarError::Magic));
        assert_eq!(all(&good[..700]), Err(TarError::Truncated));
        assert_eq!(all(&good[..512]), Err(TarError::Truncated));
        assert_eq!(all(&[]), Err(TarError::Truncated));
        let mut trailing = good.clone();
        let n = trailing.len();
        trailing[n - 1] = 1;
        assert_eq!(all(&trailing), Err(TarError::Trailing));
    }

    fn base256(v: u64) -> [u8; 12] {
        let mut f = [0u8; 12];
        f[0] = 0x80;
        f[4..].copy_from_slice(&v.to_be_bytes());
        f
    }

    /// Sizes near `u64::MAX`, in a header and in a pax record, refuse
    /// without wrapping (review P150-C5).
    #[test]
    fn huge_sizes_refused_without_overflow() {
        for v in [
            u64::MAX,
            u64::MAX - 1,
            u64::MAX - 510,
            u64::MAX - 511,
            u64::MAX - 512,
            1 << 63,
        ] {
            let mut t = write::sized("./a", b'0', base256(v)).to_vec();
            t.extend_from_slice(&[0u8; 4096]);
            assert_eq!(all(&t), Err(TarError::TooLarge), "{v}");
            // A pax size the same.
            let body = format!(" size={v}\n");
            let n = body.len() + 2;
            let rec = format!("{n}{body}");
            assert_eq!(rec.len(), n);
            let mut t = tar(&[E::Raw(b'x', "pax", rec.as_bytes())], false);
            t.truncate(1024);
            t.extend_from_slice(&tar(&[E::File("./a", b"")], false));
            assert_eq!(all(&t), Err(TarError::TooLarge), "pax {v}");
        }
        // Exactly the budget fits (header, data and both end blocks); data
        // one byte past what is left after the header does not.
        let lim = Limits {
            bytes: 512 + 1024 + 1024,
            ..Limits::DEB
        };
        let fits = tar(&[E::File("./a", &[1u8; 1024])], false);
        assert!(read(&mut &fits[..1536 + 1024], &lim, |_, _| Keep::Skip).is_ok());
        let over = tar(&[E::File("./a", &[1u8; 2049])], false);
        assert_eq!(
            read(&mut &over[..], &lim, |_, _| Keep::Skip),
            Err(TarError::TooLarge)
        );
    }

    #[test]
    fn owners_read_from_header_and_pax() {
        let t = tar(&[E::Symlink("./lib", "usr/lib")], true);
        let got = all(&t).unwrap();
        assert_eq!((got[0].uid, got[0].uname.as_str()), (0, ""));
        assert!(got[0].root_owned());
        let mut h = write::sized("./lib", b'2', *b"00000000000\0");
        h[108..116].copy_from_slice(b"0001750\0");
        h[265..270].copy_from_slice(b"demo\0");
        h[157..164].copy_from_slice(b"usr/lib");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut t = h.to_vec();
        t.extend_from_slice(&[0u8; 1024]);
        let got = all(&t).unwrap();
        assert_eq!((got[0].uid, got[0].uname.as_str()), (1000, "demo"));
        assert!(!got[0].root_owned());
        // pax overrides each.
        for (rec, uid, uname) in [
            ("12 uid=1000\n", 1000, ""),
            ("15 uname=demo1\n", 0, "demo1"),
        ] {
            assert_eq!(rec.len(), rec[..2].parse::<usize>().unwrap());
            let t = tar(
                &[
                    E::Raw(b'x', "pax", rec.as_bytes()),
                    E::Symlink("./lib", "usr/lib"),
                ],
                false,
            );
            let got = all(&t).unwrap();
            assert_eq!((got[0].uid, got[0].uname.as_str()), (uid, uname));
            assert!(!got[0].root_owned());
        }
        // A pax owner with no entry after it is truncated, a uid or a user
        // name alike (**designer's call**: an error, like any pax header
        // left pending, review P154 note b).
        for rec in [&b"12 uid=1000\n"[..], b"15 uname=demo1\n"] {
            let t = tar(&[E::Raw(b'x', "pax", rec)], false);
            assert_eq!(all(&t), Err(TarError::Truncated));
        }
    }

    /// A link header with this raw uid field and user name.
    fn owned_link(uid: [u8; 8], uname: &[u8]) -> Vec<u8> {
        let mut h = write::sized("./lib", b'2', *b"00000000000\0");
        h[108..116].copy_from_slice(&uid);
        h[157..164].copy_from_slice(b"usr/lib");
        h[265..265 + uname.len()].copy_from_slice(uname);
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h.to_vec()
    }

    #[test]
    fn owners_in_base_256_and_pax_together_and_reset() {
        // GNU base-256 uids.
        for (field, uid) in [
            ([0x80, 0, 0, 0, 0, 0, 0x03, 0xe8], 1000u64),
            ([0x80, 0, 0, 0, 0, 0, 0, 0], 0),
            ([0x80, 0, 0, 0, 1, 0, 0, 0], 1 << 24),
        ] {
            let mut t = owned_link(field, b"root");
            t.extend_from_slice(&[0u8; 1024]);
            let got = all(&t).unwrap();
            assert_eq!(got[0].uid, uid);
            assert_eq!(got[0].root_owned(), uid == 0);
        }
        // pax uid and uname in one header, then an entry with none: the
        // overrides apply to the next entry only.
        let rec = b"12 uid=1000\n15 uname=demo1\n";
        let t = tar(
            &[
                E::Raw(b'x', "pax", rec),
                E::Symlink("./lib", "usr/lib"),
                E::Symlink("./bin", "usr/bin"),
            ],
            false,
        );
        let got = all(&t).unwrap();
        assert_eq!((got[0].uid, got[0].uname.as_str()), (1000, "demo1"));
        assert_eq!((got[1].uid, got[1].uname.as_str()), (0, ""));
        assert!(!got[0].root_owned() && got[1].root_owned());
        // A pax uid that is not digits.
        let t = tar(
            &[
                E::Raw(b'x', "pax", b"11 uid=-1x\n"),
                E::Symlink("./lib", "usr/lib"),
            ],
            false,
        );
        assert_eq!(all(&t), Err(TarError::Field));
    }

    #[test]
    fn orphan_pax_size_refused() {
        let rec = "11 size=10\n";
        assert_eq!(rec.len(), 11);
        let t = tar(&[E::Raw(b'x', "pax", rec.as_bytes())], false);
        assert_eq!(all(&t), Err(TarError::Truncated));
    }

    /// The safe entry first, the unsafe one second: refused, not judged on
    /// the first (review P150-C3).
    #[test]
    fn duplicate_paths_refused() {
        for (a, b) in [
            (
                "./usr/lib/systemd/system/demo.service",
                "./usr/lib/systemd/system/demo.service",
            ),
            (
                "./usr/lib/systemd/system/demo.service",
                "usr/lib/systemd/system/demo.service",
            ),
            ("./usr/lib/", "./usr/lib"),
        ] {
            let t = tar(
                &[
                    E::File(a, b"[Unit]\n"),
                    E::File(b, b"[Unit]\nFailureAction=reboot\n"),
                ],
                false,
            );
            assert_eq!(all(&t), Err(TarError::Duplicate), "{a} {b}");
        }
        let t = tar(
            &[E::Dir("./"), E::Dir("./usr/"), E::Dir("./usr/lib/")],
            false,
        );
        assert!(all(&t).is_ok());
    }

    #[test]
    fn caps_hold() {
        let t = tar(&[E::File("./a", &[7u8; 4096])], false);
        let small = Limits {
            bytes: 2048,
            ..Limits::DEB
        };
        assert_eq!(
            read(&mut &t[..], &small, |_, _| Keep::Skip),
            Err(TarError::TooLarge)
        );
        let few = Limits {
            entries: 1,
            ..Limits::DEB
        };
        let two = tar(&[E::File("./a", b""), E::File("./b", b"")], false);
        assert_eq!(
            read(&mut &two[..], &few, |_, _| Keep::Skip),
            Err(TarError::TooMany)
        );
        let kept = Limits {
            kept: 1,
            ..Limits::DEB
        };
        assert_eq!(
            read(&mut &two[..], &kept, |_, _| Keep::Name),
            Err(TarError::TooMany)
        );
        // Content over its cap is kept as too large, not read into memory.
        let got = read(&mut &t[..], &Limits::DEB, |_, _| Keep::Content(100)).unwrap();
        assert_eq!(got[0].data, Data::TooLarge);
        let name = "a".repeat(5000);
        let long = tar(&[E::File(&name, b"")], true);
        assert_eq!(all(&long), Err(TarError::TooLarge));
    }
}
