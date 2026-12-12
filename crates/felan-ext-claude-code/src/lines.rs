use std::io;
use tokio::io::AsyncBufReadExt;

pub(crate) struct Lines<R> {
    reader: tokio::io::BufReader<R>,
    partial: Vec<u8>,
    limit: usize,
}

impl<R: tokio::io::AsyncRead + Unpin> Lines<R> {
    pub(crate) fn new(reader: R, limit: usize) -> Self {
        Self {
            reader: tokio::io::BufReader::new(reader),
            partial: Vec::new(),
            limit,
        }
    }

    pub(crate) async fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            let buf = self.reader.fill_buf().await?;
            if buf.is_empty() {
                return Ok((!self.partial.is_empty()).then(|| std::mem::take(&mut self.partial)));
            }
            let newline = buf.iter().position(|&b| b == b'\n');
            let end = newline.unwrap_or(buf.len());
            if self.partial.len() + end > self.limit {
                return Err(io::Error::other("JSON line exceeded the size limit"));
            }
            self.partial.extend_from_slice(&buf[..end]);
            self.reader.consume(end + usize::from(newline.is_some()));
            if newline.is_some() {
                return Ok(Some(std::mem::take(&mut self.partial)));
            }
        }
    }
}
