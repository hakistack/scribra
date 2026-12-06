//! Output sinks.
//!
//! A render writes text chunks to an [`Output`]. Implementations exist for
//! `String`, any [`std::fmt::Write`] ([`FmtOutput`]) and any
//! [`std::io::Write`] ([`IoOutput`]). Write failures abort the render with an
//! [`crate::ErrorKind::Io`] error; text already written to a streaming sink
//! stays written.

use std::fmt;
use std::io;

/// A destination for rendered text.
pub trait Output {
    /// Writes a chunk.
    fn write_str(&mut self, text: &str) -> Result<(), String>;

    /// Flushes buffered text (called once at the end of a render).
    fn flush(&mut self) -> Result<(), String> {
        Ok(())
    }
}

impl Output for String {
    fn write_str(&mut self, text: &str) -> Result<(), String> {
        self.push_str(text);
        Ok(())
    }
}

impl<T: Output + ?Sized> Output for &mut T {
    fn write_str(&mut self, text: &str) -> Result<(), String> {
        (**self).write_str(text)
    }

    fn flush(&mut self) -> Result<(), String> {
        (**self).flush()
    }
}

/// Adapts a [`fmt::Write`].
#[derive(Debug)]
pub struct FmtOutput<W: fmt::Write>(pub W);

impl<W: fmt::Write> Output for FmtOutput<W> {
    fn write_str(&mut self, text: &str) -> Result<(), String> {
        self.0.write_str(text).map_err(|e| e.to_string())
    }
}

/// Adapts an [`io::Write`], encoding UTF-8. Writes are forwarded as they
/// happen; wrap the writer in a [`io::BufWriter`] for many small chunks.
#[derive(Debug)]
pub struct IoOutput<W: io::Write>(pub W);

impl<W: io::Write> Output for IoOutput<W> {
    fn write_str(&mut self, text: &str) -> Result<(), String> {
        self.0.write_all(text.as_bytes()).map_err(|e| e.to_string())
    }

    fn flush(&mut self) -> Result<(), String> {
        self.0.flush().map_err(|e| e.to_string())
    }
}
