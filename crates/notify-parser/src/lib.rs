use serde_json::Value;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::{Duration, Instant},
};

pub const BATCH_BYTES: usize = 2 * 1024 * 1024;
const MAX_LINE: usize = 4 * 1024 * 1024;
const ANCHOR_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FileId(u64, u64);

impl FileId {
    #[cfg(unix)]
    pub fn read(file: &File) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        Ok(Self(meta.dev(), meta.ino()))
    }

    #[cfg(windows)]
    pub fn read(file: &File) -> io::Result<Self> {
        use std::{mem::MaybeUninit, os::windows::io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
        // The API initializes the output structure when it returns success.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let info = unsafe { info.assume_init() };
        Ok(Self(
            info.dwVolumeSerialNumber.into(),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        ))
    }
}

pub struct Record {
    pub value: Value,
    pub historical: bool,
}

#[derive(Default)]
pub struct Batch {
    pub records: Vec<Record>,
    pub more: bool,
    pub reset: bool,
    pub invalid: usize,
    pub read_time: Duration,
    pub parse_time: Duration,
}

/// Byte cursor for either JSONL or a line-oriented text log.
pub struct LineCursor {
    id: FileId,
    offset: u64,
    seed_end: u64,
    partial: Vec<u8>,
    anchor: Vec<u8>,
    discard_line: bool,
}

impl LineCursor {
    pub fn attach(file: &mut File, seed_bytes: Option<u64>) -> io::Result<Self> {
        let size = file.metadata()?.len();
        Self::attach_history(
            file,
            seed_bytes.unwrap_or_default(),
            seed_bytes.map_or(0, |_| size),
        )
    }

    pub fn attach_history(file: &mut File, seed_bytes: u64, seed_end: u64) -> io::Result<Self> {
        let id = FileId::read(file)?;
        let seed_end = seed_end.min(file.metadata()?.len());
        let offset = seed_end.saturating_sub(seed_bytes);
        let anchor = read_anchor(file, offset)?;
        Ok(Self {
            id,
            offset,
            seed_end,
            partial: Vec::new(),
            discard_line: offset != 0 && anchor.last() != Some(&b'\n'),
            anchor,
        })
    }

    pub fn identity(&self) -> FileId {
        self.id
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn jsonl(&mut self, file: &mut File) -> io::Result<Batch> {
        let mut batch = Batch::default();
        let mut lines = Vec::new();
        let meta = self.read(file, |line, historical| {
            lines.push((line.to_vec(), historical))
        })?;
        let start = Instant::now();
        for (line, historical) in lines {
            let line = line.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&line);
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match serde_json::from_slice(line) {
                Ok(value) => batch.records.push(Record { value, historical }),
                Err(_) => batch.invalid += 1,
            }
        }
        batch.parse_time = start.elapsed();
        batch.more = meta.more;
        batch.reset = meta.reset;
        batch.invalid += meta.oversize;
        batch.read_time = meta.read_time;
        Ok(batch)
    }

    pub fn read(
        &mut self,
        file: &mut File,
        mut receive: impl FnMut(&[u8], bool),
    ) -> io::Result<LineBatch> {
        let start = Instant::now();
        let id = FileId::read(file)?;
        let size = file.metadata()?.len();
        let reset =
            id != self.id || size < self.offset || read_anchor(file, self.offset)? != self.anchor;
        let offset = if reset { 0 } else { self.offset };
        file.seek(SeekFrom::Start(offset))?;
        let to_read = size.saturating_sub(offset).min(BATCH_BYTES as u64);
        let mut bytes = Vec::with_capacity(to_read as usize);
        file.take(to_read).read_to_end(&mut bytes)?;
        let read_time = start.elapsed();

        if reset {
            self.id = id;
            self.offset = 0;
            self.seed_end = 0;
            self.partial.clear();
            self.anchor.clear();
            self.discard_line = false;
        }
        let mut oversize = 0;
        let mut consumed = offset;
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            consumed += part.len() as u64;
            let terminated = part.last() == Some(&b'\n');
            if !self.discard_line && self.partial.len() + part.len() <= MAX_LINE {
                self.partial.extend_from_slice(part);
            } else if !self.discard_line {
                oversize += 1;
                self.partial.clear();
                self.discard_line = true;
            }
            if terminated {
                if !self.discard_line {
                    let line = &self.partial[..self.partial.len() - 1];
                    receive(
                        line.strip_suffix(b"\r").unwrap_or(line),
                        consumed <= self.seed_end,
                    );
                }
                self.partial.clear();
                self.discard_line = false;
            }
        }
        if self.partial.is_empty() && self.partial.capacity() > 64 * 1024 {
            self.partial = Vec::new();
        }
        if bytes.len() >= ANCHOR_BYTES {
            self.anchor = bytes[bytes.len() - ANCHOR_BYTES..].to_vec();
        } else if !bytes.is_empty() {
            let keep = ANCHOR_BYTES - bytes.len();
            self.anchor.drain(..self.anchor.len().saturating_sub(keep));
            self.anchor.extend_from_slice(&bytes);
        }
        self.offset = consumed;
        Ok(LineBatch {
            reset,
            more: consumed < size && to_read != 0 && !bytes.is_empty(),
            oversize,
            read_time,
        })
    }
}

pub struct LineBatch {
    pub reset: bool,
    pub more: bool,
    pub oversize: usize,
    pub read_time: Duration,
}

fn read_anchor(file: &mut File, offset: u64) -> io::Result<Vec<u8>> {
    let start = offset.saturating_sub(ANCHOR_BYTES as u64);
    let mut bytes = Vec::with_capacity((offset - start) as usize);
    if offset != 0 {
        file.seek(SeekFrom::Start(start))?;
        file.take(offset - start).read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

pub fn open_regular(path: &Path) -> io::Result<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    File::open(path)
}
