//! A sealed helper reads a ZIP snapshot. No archive path is written to disk.
//! The calling process validates every entry again before exposing a copy.
use agent_domain::workfiles::portable;
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read, Write},
    sync::Arc,
};

const FILES: usize = 4096;
const SIZE: usize = 64 * 1024 * 1024;
pub(crate) const MAX_WIRE: u64 = (SIZE + FILES * 300) as u64;

#[derive(Clone)]
pub struct Entry {
    pub index: usize,
    pub data: Arc<[u8]>,
    pub executable: bool,
    pub directory: bool,
}
pub type Entries = BTreeMap<String, Entry>;

// Preserve empty directories and executable bits. Refuse inputs that cannot
// round-trip safely instead of returning a silently truncated candidate.
pub fn open(mut file: File) -> Result<Entries> {
    let wire = super::paper::run_bounded(&mut file, ["folder".into()], MAX_WIRE)?;
    parse(&wire)
}

pub(crate) fn read(file: File, mut out: impl Write) -> Result<()> {
    let mut archive = zip::ZipArchive::new(file)?;
    ensure!(archive.len() <= FILES);
    let mut size = 0;
    out.write_all(&(archive.len() as u32).to_be_bytes())?;
    for i in 0..archive.len() {
        let mut f = archive.by_index(i)?;
        let dir = f.is_dir();
        let name = if dir {
            f.name().strip_suffix('/').context("directory")?
        } else {
            f.name()
        };
        ensure!(portable(name) && !f.is_symlink() && f.enclosed_name().is_some() && !f.encrypted());
        let len = usize::try_from(f.size())?;
        ensure!(len <= SIZE - size && (!dir || len == 0));
        size += len;
        let flag = if dir {
            2
        } else {
            u8::from(f.unix_mode().unwrap_or_default() & 0o111 != 0)
        };
        out.write_all(&[flag])?;
        out.write_all(&(name.len() as u32).to_be_bytes())?;
        out.write_all(name.as_bytes())?;
        out.write_all(&(len as u32).to_be_bytes())?;
        ensure!(io::copy(&mut f.by_ref().take(len as u64 + 1), &mut out)? == len as u64);
    }
    Ok(())
}

fn number(wire: &mut &[u8]) -> Result<usize> {
    let mut b = [0; 4];
    wire.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b) as usize)
}
fn parse(mut wire: &[u8]) -> Result<Entries> {
    let count = number(&mut wire)?;
    ensure!(count <= FILES);
    let mut names = BTreeSet::new();
    let mut plain = BTreeSet::new();
    let mut dirs = BTreeSet::new();
    let mut entries = Entries::new();
    let mut size = 0;
    for index in 1..=count {
        let mut flag = [0];
        wire.read_exact(&mut flag)?;
        ensure!(flag[0] <= 2);
        let len = number(&mut wire)?;
        ensure!(len <= wire.len() && len <= 225);
        let path = std::str::from_utf8(&wire[..len])?.to_string();
        wire = &wire[len..];
        let data = number(&mut wire)?;
        let directory = flag[0] == 2;
        ensure!(
            data <= wire.len()
                && data <= SIZE - size
                && (!directory || data == 0)
                && portable(&path)
        );
        let folded = path.to_lowercase();
        ensure!(names.insert(folded.clone()));
        for (i, _) in folded.match_indices('/') {
            ensure!(!plain.contains(&folded[..i]));
            dirs.insert(folded[..i].to_owned());
        }
        if !directory {
            ensure!(!dirs.contains(&folded));
            plain.insert(folded);
        }
        size += data;
        entries.insert(
            path,
            Entry {
                index,
                data: Arc::from(&wire[..data]),
                executable: flag[0] == 1,
                directory,
            },
        );
        wire = &wire[data..];
    }
    ensure!(wire.is_empty());
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example(names: &[&str]) -> Result<Entries> {
        use std::io::Seek;
        let mut zip = zip::ZipWriter::new(tempfile::tempfile()?);
        for &name in names {
            zip.start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )?;
            zip.write_all(b"abc")?;
        }
        let mut f = zip.finish()?;
        f.rewind()?;
        let mut wire = Vec::new();
        read(f, &mut wire)?;
        parse(&wire)
    }
    #[test]
    fn case_collisions_and_subtree_aliases_cannot_replace_entries() {
        assert_eq!(
            &*example(&["src/lib.rs", "main.py"]).unwrap()["main.py"].data,
            b"abc"
        );
        for group in [
            &["x", "X"],
            &["src", "src/dir"],
            &["X/dir/other", "x"],
            &["../q", "qq"],
            &["c:nul", "x"],
        ] {
            assert!(example(group).is_err());
        }
        assert!(parse(&u32::MAX.to_be_bytes()).is_err())
    }
}
