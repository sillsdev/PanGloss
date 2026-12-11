//! The in-memory run buffer: words are zstd-compressed into a spool and replayed into a writer on flush.

use std::io::{BufRead, BufReader, BufWriter, Read, Seek};
use std::num::NonZeroUsize;

use super::run_writer::StatsRunWriter;
use super::spool::Record;
use super::StatsCache;
use crate::error::StatsError;
use crate::model::{RunMetadata, WordRecord};

/// Keeps up to 4 MiB of compressed observations in memory by default, plus the codec buffers.
/// No cache transaction is opened until `flush`; dropping the buffer discards all pending words.
#[must_use = "flush the buffered stats run to persist its words"]
pub struct StatsRunBuffer {
    pub(super) records: Option<SpoolEncoder>,
    capacity: usize,
    word_count: usize,
    failed: bool,
}

type SpoolEncoder = BufWriter<zstd::stream::write::Encoder<'static, tempfile::SpooledTempFile>>;

impl Default for StatsRunBuffer {
    fn default() -> Self {
        Self::with_capacity(4 * 1024 * 1024)
    }
}

impl StatsRunBuffer {
    /// Spills the compressed stream to an unnamed file after `bytes` in memory.
    pub fn with_capacity(bytes: usize) -> Self {
        Self {
            records: None,
            capacity: bytes,
            word_count: 0,
            failed: false,
        }
    }

    pub(super) fn encode_spool(
        spool: tempfile::SpooledTempFile,
    ) -> Result<SpoolEncoder, std::io::Error> {
        let mut encoder = zstd::stream::write::Encoder::new(spool, -4)?;
        encoder.include_checksum(true)?;
        Ok(BufWriter::with_capacity(64 * 1024, encoder))
    }

    pub(super) fn encoder(&mut self) -> Result<&mut SpoolEncoder, StatsError> {
        if self.records.is_none() {
            self.records = Some(Self::encode_spool(tempfile::spooled_tempfile(
                self.capacity,
            ))?);
        }
        Ok(self.records.as_mut().expect("initialized stats spool"))
    }

    pub fn write_word(&mut self, word: &WordRecord) -> Result<(), StatsError> {
        self.append(|encoder| word.encode(encoder))
    }

    pub(super) fn append(
        &mut self,
        encode: impl FnOnce(&mut SpoolEncoder) -> std::io::Result<()>,
    ) -> Result<(), StatsError> {
        if self.failed {
            return Err(StatsError::RunWriteFailed);
        }
        self.failed = true;
        encode(self.encoder()?)?;
        self.word_count += 1;
        self.failed = false;
        Ok(())
    }

    /// Publishes the whole buffered run atomically; serialization or SQL errors discard it.
    pub fn flush(
        self,
        cache: StatsCache,
        run: &RunMetadata,
    ) -> Result<(StatsCache, i64), StatsError> {
        self.seal()?.replay(cache, run, None)
    }

    pub(super) fn seal(self) -> Result<SealedRun, StatsError> {
        if self.failed {
            return Err(StatsError::RunWriteFailed);
        }
        let encoder = match self.records {
            Some(records) => records,
            None => Self::encode_spool(tempfile::spooled_tempfile(self.capacity))?,
        };
        let mut records = encoder
            .into_inner()
            .map_err(|error| error.into_error())?
            .finish()?;
        records.rewind()?;
        Ok(SealedRun {
            records,
            word_count: self.word_count,
        })
    }
}

pub(super) struct SealedRun {
    records: tempfile::SpooledTempFile,
    word_count: usize,
}

impl SealedRun {
    pub(super) fn replay(
        self,
        cache: StatsCache,
        run: &RunMetadata,
        chunk: Option<NonZeroUsize>,
    ) -> Result<(StatsCache, i64), StatsError> {
        self.replay_into(cache.into_run(run)?, run, chunk)
    }

    pub(super) fn replay_into(
        self,
        writer: StatsRunWriter,
        run: &RunMetadata,
        chunk: Option<NonZeroUsize>,
    ) -> Result<(StatsCache, i64), StatsError> {
        let spilled = self.records.is_rolled();
        let decoder = zstd::stream::read::Decoder::new(self.records)?;
        replay_records(decoder, spilled, self.word_count, writer, run, chunk)
    }
}

fn replay_records(
    records: impl Read + Send,
    spilled: bool,
    word_count: usize,
    mut writer: StatsRunWriter,
    run: &RunMetadata,
    chunk_size: Option<NonZeroUsize>,
) -> Result<(StatsCache, i64), StatsError> {
    let mut records = BufReader::new(records);
    let mut replayed = 0;
    let mut write = |word: WordRecord| {
        writer.write_chunked(&word, run, chunk_size)?;
        replayed += 1;
        Ok::<_, StatsError>(())
    };
    if spilled {
        std::thread::scope(|scope| -> Result<(), StatsError> {
            let (send, receive) = std::sync::mpsc::sync_channel(0);
            let decoder = std::thread::Builder::new()
                .name("stats-spool-read".into())
                .spawn_scoped(scope, move || -> Result<(), StatsError> {
                    while !records.fill_buf()?.is_empty() {
                        if send.send(WordRecord::decode(&mut records)?).is_err() {
                            break;
                        }
                    }
                    Ok(())
                })?;
            for word in receive {
                write(word)?;
            }
            decoder
                .join()
                .map_err(|_| std::io::Error::other("stats spool decoder panicked"))?
        })?;
    } else {
        while !records.fill_buf()?.is_empty() {
            write(WordRecord::decode(&mut records)?)?;
        }
    }
    if replayed != word_count {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "binary stats spool word count mismatch",
        )
        .into());
    }
    writer.finish()
}
