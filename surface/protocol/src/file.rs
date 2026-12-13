//! File-backed regions for producers and tools. The game side maps the same file itself.

use std::fs::OpenOptions;
use std::io;
use std::path::Path;

use memmap2::MmapMut;

use crate::{Layout, OpenError, Region};

/// A region backed by a file mapping; keeps the mapping alive alongside the view.
pub struct MappedRegion {
    _map: MmapMut,
    pub region: Region,
}

fn bad(e: OpenError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("surface region: {e:?}"))
}

impl MappedRegion {
    /// Creates (or truncates) `path` and lays out a fresh region in it.
    pub fn create(path: &Path, max_width: u32, max_height: u32) -> io::Result<MappedRegion> {
        let size = Layout::new(max_width, max_height).size;
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        f.set_len(size as u64)?;
        // SAFETY: the file is the shared region; access follows the protocol.
        let mut map = unsafe { MmapMut::map_mut(&f)? };
        let region = unsafe { Region::init(map.as_mut_ptr(), map.len(), max_width, max_height) }.map_err(bad)?;
        Ok(MappedRegion { _map: map, region })
    }

    /// Opens a region someone else created at `path`.
    pub fn open(path: &Path) -> io::Result<MappedRegion> {
        let f = OpenOptions::new().read(true).write(true).open(path)?;
        let mut map = unsafe { MmapMut::map_mut(&f)? };
        let region = unsafe { Region::open(map.as_mut_ptr(), map.len()) }.map_err(bad)?;
        Ok(MappedRegion { _map: map, region })
    }
}
