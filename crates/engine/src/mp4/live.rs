//! The recording file as the instant replay sees it: still being written, and read back from the same handle.

use super::Sink;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

fn lock(file: &Mutex<File>) -> MutexGuard<'_, File> {
    file.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the writer writes to. On Windows the writer's lock keeps out every other handle of the file, so
/// readers share this one; its single cursor is why each call takes the mutex and a read puts the cursor back.
pub(super) struct Live(Arc<Mutex<File>>);

impl Live {
    pub(super) fn new(file: File) -> Self {
        Self(Arc::new(Mutex::new(file)))
    }
}

impl Write for Live {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        lock(&self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        lock(&self.0).flush()
    }
}

impl Seek for Live {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        lock(&self.0).seek(to)
    }
}

impl Sink for Live {
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        lock(&self.0).set_len(len)
    }

    fn sync(&mut self) -> io::Result<()> {
        lock(&self.0).sync_all()
    }

    /// Closing is not enough on Unix: a child process that is just starting may still hold a copy of the descriptor.
    fn release(&mut self) {
        let _ = lock(&self.0).unlock();
    }

    fn source(&self, entry: Vec<u8>) -> Option<Source> {
        Some(Source { file: Arc::downgrade(&self.0), entry })
    }
}

/// A recording that is being written, without keeping its file open once the writer is gone.
#[derive(Clone)]
pub struct Source {
    file: Weak<Mutex<File>>,
    entry: Vec<u8>,
}

impl Source {
    /// None when the writer has finished.
    pub fn reader(&self) -> Option<Reader> {
        Some(Reader { file: self.file.upgrade()?, entry: self.entry.clone() })
    }
}

/// Keeps the file open for as long as a save reads from it.
pub struct Reader {
    file: Arc<Mutex<File>>,
    entry: Vec<u8>,
}

impl Reader {
    /// The sample entry of the video track: the parameter sets that the samples need.
    pub fn entry(&self) -> &[u8] {
        &self.entry
    }

    /// Replaces `buf` with the `size` bytes at `at`. The writer seeks before every write, but not between its seek and its write.
    pub fn read(&self, at: u64, size: u32, buf: &mut Vec<u8>) -> io::Result<()> {
        let mut file = lock(&self.file);
        let back = file.stream_position()?;
        file.seek(SeekFrom::Start(at))?;
        buf.clear();
        buf.resize(size as usize, 0);
        let done = file.read_exact(buf);
        file.seek(SeekFrom::Start(back))?;
        done
    }
}
