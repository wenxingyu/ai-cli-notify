use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::PathBuf,
};

#[derive(Default)]
pub(super) struct LogCursor {
    path: Option<PathBuf>,
    offset: u64,
}

impl LogCursor {
    pub(super) fn read(&mut self, path: Option<PathBuf>) -> Vec<String> {
        let Some(path) = path else {
            return Vec::new();
        };
        let outcome = (|| -> io::Result<Vec<String>> {
            let mut file = fs::File::open(&path)?;
            let len = file.metadata()?.len();
            if self.path.as_ref() != Some(&path) || self.offset > len {
                self.offset = len.saturating_sub(64 * 1024);
                self.path = Some(path);
            }
            file.seek(SeekFrom::Start(self.offset))?;
            let mut bytes = Vec::new();
            file.take(128 * 1024).read_to_end(&mut bytes)?;
            let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') else {
                if bytes.len() == 128 * 1024 {
                    self.offset += bytes.len() as u64;
                }
                return Ok(Vec::new());
            };
            self.offset += end as u64 + 1;
            Ok(String::from_utf8_lossy(&bytes[..end])
                .lines()
                .map(str::to_owned)
                .collect())
        })();
        outcome.unwrap_or_default()
    }
}
