//! Source text, byte spans and line/column positions.

use std::fmt;
use std::sync::Arc;

/// A half-open byte range `[start, end)` into a [`SourceFile`].
///
/// Offsets are stored as `u32` to keep syntax nodes compact. Sources larger
/// than 4 GiB are rejected before lexing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Span {
    /// Inclusive start byte offset.
    pub start: u32,
    /// Exclusive end byte offset.
    pub end: u32,
}

impl Span {
    /// Creates a new span. `end` is clamped so that `end >= start`.
    #[inline]
    pub const fn new(start: u32, end: u32) -> Self {
        let end = if end < start { start } else { end };
        Self { start, end }
    }

    /// Creates an empty span located at `offset`.
    #[inline]
    pub const fn empty(offset: u32) -> Self {
        Self { start: offset, end: offset }
    }

    /// Length of the span in bytes.
    #[inline]
    pub const fn len(&self) -> u32 {
        self.end - self.start
    }

    /// Returns `true` if the span covers no bytes.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Returns the smallest span covering both `self` and `other`.
    #[inline]
    pub fn cover(self, other: Span) -> Span {
        Span::new(self.start.min(other.start), self.end.max(other.end))
    }

    /// Returns a copy of this span with a different end.
    #[inline]
    pub fn with_end(self, end: u32) -> Span {
        Span::new(self.start, end)
    }

    /// Returns the span as a `usize` range.
    #[inline]
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// A zero-based line/column position.
///
/// Columns are counted in UTF-16 code units, matching the reference engine so
/// that diagnostics point at identical locations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Position {
    /// Zero-based line.
    pub line: u32,
    /// Zero-based column (UTF-16 code units).
    pub column: u32,
}

impl fmt::Display for Position {
    /// Formats the position one-based as `line,column`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{}", self.line.wrapping_add(1), self.column.wrapping_add(1))
    }
}

impl Position {
    /// Position used for diagnostics reported at the end of the input; it is
    /// displayed as `0,0` like the reference engine's end-of-file marker.
    pub const EOF: Position = Position { line: u32::MAX, column: u32::MAX };
}

/// An immutable, cheaply clonable source document.
#[derive(Clone)]
pub struct SourceFile {
    inner: Arc<SourceInner>,
}

struct SourceInner {
    name: Arc<str>,
    text: Arc<str>,
    line_starts: Vec<u32>,
}

impl fmt::Debug for SourceFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceFile").field("name", &self.inner.name).field("len", &self.inner.text.len()).finish()
    }
}

/// Maximum supported source size: offsets must fit in a `u32`.
pub const MAX_SOURCE_LEN: usize = u32::MAX as usize - 1;

impl SourceFile {
    /// Creates a new source document.
    ///
    /// Texts longer than [`MAX_SOURCE_LEN`] are truncated; callers enforcing
    /// a configurable limit should check the length before calling this.
    pub fn new(name: impl Into<Arc<str>>, text: impl Into<Arc<str>>) -> Self {
        let mut text: Arc<str> = text.into();
        if text.len() > MAX_SOURCE_LEN {
            let mut cut = MAX_SOURCE_LEN;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text = Arc::from(&text[..cut]);
        }
        let line_starts = compute_line_starts(&text);
        Self { inner: Arc::new(SourceInner { name: name.into(), text, line_starts }) }
    }

    /// Name of the document (used in diagnostics).
    #[inline]
    pub fn name(&self) -> &str {
        &self.inner.name
    }

    /// Shared name of the document.
    #[inline]
    pub fn name_arc(&self) -> &Arc<str> {
        &self.inner.name
    }

    /// Full text of the document.
    #[inline]
    pub fn text(&self) -> &str {
        &self.inner.text
    }

    /// Shared text of the document.
    #[inline]
    pub fn text_arc(&self) -> &Arc<str> {
        &self.inner.text
    }

    /// Returns the text covered by `span`, or an empty string when the span is
    /// out of bounds or not on character boundaries.
    #[inline]
    pub fn slice(&self, span: Span) -> &str {
        self.inner.text.get(span.range()).unwrap_or("")
    }

    /// Returns `true` if both handles point to the same document.
    #[inline]
    pub fn ptr_eq(&self, other: &SourceFile) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Computes the zero-based line/column position of a byte offset.
    pub fn position(&self, offset: u32) -> Position {
        let starts = &self.inner.line_starts;
        let line = match starts.binary_search(&offset) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        };
        let line_start = starts.get(line).copied().unwrap_or(0) as usize;
        let text = &self.inner.text;
        let mut end = (offset as usize).min(text.len());
        while end > line_start && !text.is_char_boundary(end) {
            end -= 1;
        }
        let column: usize = text[line_start..end].chars().map(char::len_utf16).sum();
        Position { line: line as u32, column: column as u32 }
    }

    /// Formats a location as `name(line,column)` (one-based), the format used
    /// by the reference engine for diagnostics.
    pub fn location(&self, offset: u32) -> String {
        format!("{}({})", self.name(), self.position(offset))
    }
}

/// Lines start after `\n`, or after a `\r` that is not followed by `\n`.
fn compute_line_starts(text: &str) -> Vec<u32> {
    let bytes = text.as_bytes();
    let mut starts = vec![0u32];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => starts.push((i + 1) as u32),
            b'\r' if bytes.get(i + 1) != Some(&b'\n') => starts.push((i + 1) as u32),
            _ => {}
        }
        i += 1;
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_follow_reference_newline_rules() {
        let source = SourceFile::new("t", "ab\ncd\r\nef\rgh");
        assert_eq!(source.position(0), Position { line: 0, column: 0 });
        assert_eq!(source.position(3), Position { line: 1, column: 0 });
        assert_eq!(source.position(4), Position { line: 1, column: 1 });
        assert_eq!(source.position(7), Position { line: 2, column: 0 });
        assert_eq!(source.position(10), Position { line: 3, column: 0 });
        assert_eq!(source.location(4), "t(2,2)");
    }

    #[test]
    fn columns_count_utf16_units() {
        let source = SourceFile::new("t", "é😀x");
        // 'é' is 1 UTF-16 unit, '😀' is 2.
        assert_eq!(source.position(6).column, 3);
    }
}
