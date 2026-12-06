//! Bounded, no-follow reads of design files and revision bumps.
use crate::checkout::{HARD_LINKED, NOT_REGULAR};
use std::io::Read;
use super::Result;
use super::fs::{file_fingerprint, DesignStat};
#[cfg(all(test, unix))]
use crate::checkout::open_no_follow;
#[cfg(all(test, unix))]
use std::path::Path;
#[cfg(windows)]
use crate::checkout::windows_file_info;
use std::fs;

pub(super) fn bump_modified(file: &fs::File, previous: Option<&DesignStat>) -> Result<()> {
    let Some(previous) = previous else {
        return Ok(());
    };
    let modified = file
        .metadata()
        .and_then(|m| m.modified())
        .map_err(|e| e.to_string())?;
    if modified > previous.modified {
        return Ok(());
    }
    // Some filesystems round mtimes to whole seconds (or two seconds on FAT).
    for increment in [
        std::time::Duration::from_millis(1),
        std::time::Duration::from_secs(2),
    ] {
        file.set_modified(
            previous
                .modified
                .checked_add(increment)
                .ok_or("Invalid design timestamp.")?,
        )
        .map_err(|e| e.to_string())?;
        let modified = file
            .metadata()
            .and_then(|m| m.modified())
            .map_err(|e| e.to_string())?;
        if modified > previous.modified {
            return Ok(());
        }
    }
    Err("Could not advance the design file revision.".into())
}


/// Link count is checked on the opened handle, including on Windows.
pub(super) fn hard_linked_file(file: &fs::File) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata().map_err(|e| e.to_string())?.nlink() != 1)
    }
    #[cfg(windows)]
    {
        Ok(windows_file_info(file)?.links != 1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Err(HARD_LINKED.into())
    }
}
#[cfg(windows)]
pub(super) fn windows_read_stamp(file: &fs::File) -> Result<(u32, u32, u32, [u32; 2], u32, u32)> {
    let info = windows_file_info(file)?;
    if info.links != 1 {
        return Err(HARD_LINKED.into());
    }
    Ok((
        info.volume,
        info.index_high,
        info.index_low,
        info.write,
        info.size_high,
        info.size_low,
    ))
}

pub(super) fn read_file_bytes(file: fs::File, name: &str, limit: u64) -> Result<Vec<u8>> {
    read_file_with_metadata(file, name, limit).map(|(bytes, _)| bytes)
}

pub(super) fn read_file_with_metadata(
    file: fs::File,
    name: &str,
    limit: u64,
) -> Result<(Vec<u8>, fs::Metadata)> {
    let before = checked_read_metadata(&file)?;
    let bytes = read_stable_bytes(&file, name, limit, &before)?;
    Ok((bytes, before))
}

pub(super) fn read_fingerprinted(file: fs::File, name: &str, limit: u64) -> Result<(Vec<u8>, u64)> {
    let (bytes, metadata) = read_file_with_metadata(file, name, limit)?;
    let fingerprint = file_fingerprint(&bytes, &metadata)?;
    Ok((bytes, fingerprint))
}

pub(super) fn checked_read_metadata(file: &fs::File) -> Result<fs::Metadata> {
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err(NOT_REGULAR.into());
    }
    if hard_linked_file(file)? {
        return Err(HARD_LINKED.into());
    }
    Ok(metadata)
}

pub(super) fn read_stable_bytes(
    file: &fs::File,
    name: &str,
    limit: u64,
    before: &fs::Metadata,
) -> Result<Vec<u8>> {
    if before.len() > limit {
        return Err(oversized_read(name, limit));
    }
    #[cfg(windows)]
    let stamp = windows_read_stamp(file)?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let after = checked_read_metadata(file)?;
    let same_timestamp = before.modified().map_err(|e| e.to_string())?
        == after.modified().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let same_identity = {
        use std::os::unix::fs::MetadataExt;
        (
            before.dev(),
            before.ino(),
            before.ctime(),
            before.ctime_nsec(),
        ) == (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
    };
    #[cfg(windows)]
    let same_identity = stamp == windows_read_stamp(file)?;
    #[cfg(not(any(unix, windows)))]
    let same_identity = true;
    if !same_identity
        || !same_timestamp
        || before.len() != after.len()
        || after.len() != bytes.len() as u64
    {
        return Err(format!("{name} changed while reading."));
    }
    Ok(bytes)
}

pub(super) fn oversized_read(name: &str, limit: u64) -> String {
    format!("{name} is larger than {} KiB.", limit / 1024)
}
#[cfg(all(test, unix))]
pub(super) fn read_bounded(path: &Path, limit: u64) -> Result<Option<String>> {
    let file = match open_no_follow(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(NOT_REGULAR.into()),
        Err(e) => return Err(e.to_string()),
    };
    String::from_utf8(read_file_bytes(
        file,
        &path.file_name().unwrap_or_default().to_string_lossy(),
        limit,
    )?)
    .map(Some)
    .map_err(|_| "Design files must be UTF-8 text.".into())
}
