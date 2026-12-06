//! Directive attribute names: `sb-x` and its alias `data-sb-x` (ADR 0019,
//! Addendum A2).

/// The two spellings of a directive prefix.
#[derive(Clone, Debug)]
pub(crate) struct Prefix {
    /// `sb-`.
    pub plain: String,
    /// `data-sb-`.
    pub data: String,
}

impl Prefix {
    pub fn new(prefix: &str) -> Self {
        let plain = prefix.to_ascii_lowercase();
        Self { data: format!("data-{plain}"), plain }
    }

    /// The directive part of an attribute name (`for` for `sb-for` and
    /// `data-sb-for`) and whether the `data-` form was used.
    pub fn strip<'n>(&self, name: &'n str) -> Option<(&'n str, bool)> {
        if let Some(rest) = name.strip_prefix(self.data.as_str()) {
            return Some((rest, true));
        }
        name.strip_prefix(self.plain.as_str()).map(|rest| (rest, false))
    }

    pub fn is_directive(&self, name: &str) -> bool {
        self.strip(name).is_some()
    }
}

/// The attribute name of `sb-attr:NAME` / `sb-attr-NAME`.
pub(crate) fn computed_attribute_name(directive: &str) -> Option<&str> {
    directive.strip_prefix("attr:").or_else(|| directive.strip_prefix("attr-"))
}
