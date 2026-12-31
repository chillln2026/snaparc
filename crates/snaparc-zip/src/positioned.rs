use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;

/// Per-worker read-ahead buffer size (64 KB) to coalesce small ZIP Central Directory and
/// Deflate reads without adding cross-thread lock contention or noticeable RAM overhead.
const READ_BUF_SIZE: usize = 64 * 1024;

/// Lock-free positioned reader over a shared `Arc<File>` with a lazy per-handle 64 KB read cache.
///
/// Uses `FileExt::seek_read` on Windows (overlapped offset reads without mutating the shared
/// file pointer) and `FileExt::read_at` (`pread`) on Unix. Cloning a `PositionedFile` is O(1)
/// and starts with an empty cache buffer so each Rayon worker lazily allocates at most 64 KB.
pub struct PositionedFile {
    file: Arc<File>,
    pos: u64,
    len: u64,
    buf: Vec<u8>,
    buf_start: u64,
    buf_len: usize,
}

impl Clone for PositionedFile {
    fn clone(&self) -> Self {
        Self {
            file: Arc::clone(&self.file),
            pos: self.pos,
            len: self.len,
            buf: Vec::new(),
            buf_start: 0,
            buf_len: 0,
        }
    }
}

impl PositionedFile {
    pub fn open(file: File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self {
            file: Arc::new(file),
            pos: 0,
            len,
            buf: Vec::new(),
            buf_start: 0,
            buf_len: 0,
        })
    }

    #[inline]
    fn raw_read_at(file: &File, dst: &mut [u8], offset: u64) -> io::Result<usize> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            file.seek_read(dst, offset)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            file.read_at(dst, offset)
        }
    }
}

impl Read for PositionedFile {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() || self.pos >= self.len {
            return Ok(0);
        }

        // Fast-path: serve directly from per-worker 64 KB cache if current offset is covered.
        let buf_end = self.buf_start.saturating_add(self.buf_len as u64);
        if self.buf_len > 0 && self.pos >= self.buf_start && self.pos < buf_end {
            let off = (self.pos - self.buf_start) as usize;
            let avail = self.buf_len - off;
            let to_copy = avail.min(dst.len());
            dst[..to_copy].copy_from_slice(&self.buf[off..off + to_copy]);
            self.pos = self.pos.saturating_add(to_copy as u64);
            return Ok(to_copy);
        }

        // Bypass cache when caller already requests a large >= 64 KB read.
        if dst.len() >= READ_BUF_SIZE {
            let n = Self::raw_read_at(&self.file, dst, self.pos)?;
            self.pos = self.pos.saturating_add(n as u64);
            return Ok(n);
        }

        // Refill 64 KB thread-local cache in one positioned syscall.
        if self.buf.len() < READ_BUF_SIZE {
            self.buf.resize(READ_BUF_SIZE, 0);
        }
        let n = Self::raw_read_at(&self.file, &mut self.buf[..READ_BUF_SIZE], self.pos)?;
        self.buf_start = self.pos;
        self.buf_len = n;
        if n == 0 {
            return Ok(0);
        }
        let to_copy = n.min(dst.len());
        dst[..to_copy].copy_from_slice(&self.buf[..to_copy]);
        self.pos = self.pos.saturating_add(to_copy as u64);
        Ok(to_copy)
    }
}

impl Seek for PositionedFile {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next: i128 = match style {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(delta) => self.len as i128 + delta as i128,
            SeekFrom::Current(delta) => self.pos as i128 + delta as i128,
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative position",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}
