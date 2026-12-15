//! A file under a directory an extension holds a descriptor of (the one
//! `finder.directory` gives), read with `wasi:filesystem`'s own calls.

use super::finder_bindings::wasi::filesystem::types::{
    Descriptor, DescriptorFlags, DescriptorType, ErrorCode, OpenFlags, PathFlags,
};

/// How much of a file is read at once.
const PIECE: usize = 64 << 10;

/// Why a file was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unread {
    /// It is larger than was asked for: its size in bytes, or as many of
    /// them as were read before it was found to be.
    TooLarge(u64),
    /// It is not there, cannot be read, or is not a file.
    Refused(String),
}

/// What the file at `path` under `directory` holds, where it is a file
/// there of `most` bytes at most. What a link leads to outside the
/// directory is not reached: the descriptor holds every path under it.
pub async fn read_under(directory: &Descriptor, path: &str, most: u64) -> Result<Vec<u8>, Unread> {
    let said = |error: ErrorCode| Unread::Refused(format!("{path}: {error:?}"));
    let file = directory
        .open_at(
            PathFlags::SYMLINK_FOLLOW,
            path.to_string(),
            OpenFlags::empty(),
            DescriptorFlags::READ,
        )
        .await
        .map_err(said)?;
    let stat = file.stat().await.map_err(said)?;
    if !matches!(stat.type_, DescriptorType::RegularFile) {
        return Err(Unread::Refused(format!("{path} is not a file")));
    }
    if stat.size > most {
        return Err(Unread::TooLarge(stat.size));
    }
    // (It may have grown since: no more than `most` is kept.)
    let (mut stream, read) = file.read_via_stream(0);
    let mut bytes = Vec::with_capacity(stat.size as usize);
    loop {
        let (_, piece) = stream.read(Vec::with_capacity(PIECE)).await;
        if piece.is_empty() {
            break;
        }
        bytes.extend(piece);
        if bytes.len() as u64 > most {
            return Err(Unread::TooLarge(bytes.len() as u64));
        }
    }
    read.await.map_err(said)?;
    Ok(bytes)
}
