//! A small table of cultures for number and date formatting.
//!
//! The reference engine uses .NET `CultureInfo` (ICU data). Scribra ships
//! the invariant culture (the default of every render) and a few common
//! cultures. Like ICU, a syntactically valid but unknown culture name falls
//! back to its language's data, then to the invariant culture; an invalid
//! name is an error. Culture data beyond this table is a documented
//! divergence (`docs/compatibility-matrix.md`, ADR 0013).

/// Formatting data of one culture.
#[derive(Debug)]
pub(crate) struct Culture {
    pub name: &'static str,
    pub decimal_sep: &'static str,
    pub group_sep: &'static str,
    pub currency_symbol: &'static str,
    /// .NET `CurrencyPositivePattern` (0 `$n`, 1 `n$`, 2 `$ n`, 3 `n $`).
    pub currency_positive: u8,
    /// .NET `CurrencyNegativePattern` (0 `($n)`, 1 `-$n`, 5 `-n$`, 8 `-n $`).
    pub currency_negative: u8,
    /// .NET `PercentPositivePattern` (0 `n %`, 1 `n%`).
    pub percent_positive: u8,
    /// .NET `PercentNegativePattern` (0 `-n %`, 1 `-n%`).
    pub percent_negative: u8,
    pub months: [&'static str; 12],
    pub abbr_months: [&'static str; 12],
    pub days: [&'static str; 7],
    pub abbr_days: [&'static str; 7],
    pub am: &'static str,
    pub pm: &'static str,
    pub short_date: &'static str,
    pub long_time: &'static str,
    /// Separator between the number and a currency or percent symbol.
    pub symbol_space: &'static str,
}

const EN_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const EN_ABBR_MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const EN_DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const EN_ABBR_DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

pub(crate) static INVARIANT: Culture = Culture {
    name: "",
    decimal_sep: ".",
    group_sep: ",",
    currency_symbol: "\u{a4}",
    currency_positive: 0,
    currency_negative: 0,
    percent_positive: 0,
    percent_negative: 0,
    months: EN_MONTHS,
    abbr_months: EN_ABBR_MONTHS,
    days: EN_DAYS,
    abbr_days: EN_ABBR_DAYS,
    am: "AM",
    pm: "PM",
    short_date: "MM/dd/yyyy",
    long_time: "HH:mm:ss",
    symbol_space: " ",
};

static EN_US: Culture = Culture {
    name: "en-US",
    currency_symbol: "$",
    currency_negative: 1,
    percent_positive: 1,
    percent_negative: 1,
    short_date: "M/d/yyyy",
    long_time: "h:mm:ss tt",
    ..INVARIANT_COPY
};

static EN_GB: Culture = Culture {
    name: "en-GB",
    currency_symbol: "\u{a3}",
    currency_negative: 1,
    percent_positive: 1,
    percent_negative: 1,
    am: "am",
    pm: "pm",
    short_date: "dd/MM/yyyy",
    long_time: "HH:mm:ss",
    ..INVARIANT_COPY
};

static FR_FR: Culture = Culture {
    name: "fr-FR",
    decimal_sep: ",",
    group_sep: "\u{202f}",
    currency_symbol: "\u{20ac}",
    currency_positive: 3,
    currency_negative: 8,
    percent_positive: 0,
    percent_negative: 0,
    months: [
        "janvier",
        "f\u{e9}vrier",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "ao\u{fb}t",
        "septembre",
        "octobre",
        "novembre",
        "d\u{e9}cembre",
    ],
    abbr_months: [
        "janv.",
        "f\u{e9}vr.",
        "mars",
        "avr.",
        "mai",
        "juin",
        "juil.",
        "ao\u{fb}t",
        "sept.",
        "oct.",
        "nov.",
        "d\u{e9}c.",
    ],
    days: ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"],
    abbr_days: ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."],
    am: "AM",
    pm: "PM",
    short_date: "dd/MM/yyyy",
    long_time: "HH:mm:ss",
    symbol_space: "\u{a0}",
};

static DE_DE: Culture = Culture {
    name: "de-DE",
    decimal_sep: ",",
    group_sep: ".",
    currency_symbol: "\u{20ac}",
    currency_positive: 3,
    currency_negative: 8,
    percent_positive: 0,
    percent_negative: 0,
    months: [
        "Januar",
        "Februar",
        "M\u{e4}rz",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ],
    abbr_months: ["Jan.", "Feb.", "M\u{e4}rz", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez."],
    days: ["Sonntag", "Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag"],
    abbr_days: ["So.", "Mo.", "Di.", "Mi.", "Do.", "Fr.", "Sa."],
    am: "AM",
    pm: "PM",
    short_date: "dd.MM.yyyy",
    long_time: "HH:mm:ss",
    symbol_space: "\u{a0}",
};

static ES_ES: Culture = Culture {
    name: "es-ES",
    decimal_sep: ",",
    group_sep: ".",
    currency_symbol: "\u{20ac}",
    currency_positive: 3,
    currency_negative: 8,
    percent_positive: 0,
    percent_negative: 0,
    months: [
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
    ],
    abbr_months: ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"],
    days: ["domingo", "lunes", "martes", "mi\u{e9}rcoles", "jueves", "viernes", "s\u{e1}bado"],
    abbr_days: ["dom", "lun", "mar", "mi\u{e9}", "jue", "vie", "s\u{e1}b"],
    am: "a.\u{a0}m.",
    pm: "p.\u{a0}m.",
    short_date: "d/M/yyyy",
    long_time: "H:mm:ss",
    symbol_space: "\u{a0}",
};

const INVARIANT_COPY: Culture = Culture {
    name: "",
    decimal_sep: ".",
    group_sep: ",",
    currency_symbol: "\u{a4}",
    currency_positive: 0,
    currency_negative: 0,
    percent_positive: 0,
    percent_negative: 0,
    months: EN_MONTHS,
    abbr_months: EN_ABBR_MONTHS,
    days: EN_DAYS,
    abbr_days: EN_ABBR_DAYS,
    am: "AM",
    pm: "PM",
    short_date: "MM/dd/yyyy",
    long_time: "HH:mm:ss",
    symbol_space: " ",
};

static ALL: [&Culture; 6] = [&INVARIANT, &EN_US, &EN_GB, &FR_FR, &DE_DE, &ES_ES];

/// Looks up a culture by name (case-insensitive; `""` and `"iv"` are the
/// invariant culture; a bare language like `en` maps to its main culture).
pub(crate) fn find(name: &str) -> Result<&'static Culture, String> {
    let invalid = || format!("Culture is not supported. (Parameter 'name')\n{name} is an invalid culture identifier.");
    if !is_valid_name(name) {
        return Err(invalid());
    }
    let lower = name.to_ascii_lowercase().replace('_', "-");
    let normalized = match lower.as_str() {
        "" | "iv" | "invariant" => return Ok(&INVARIANT),
        "en" => "en-us",
        "fr" => "fr-fr",
        "de" => "de-de",
        "es" => "es-es",
        other => other,
    };
    if let Some(culture) = ALL.iter().find(|c| c.name.eq_ignore_ascii_case(normalized)) {
        return Ok(culture);
    }
    // Well-formed but unknown names resolve like ICU does: to the data of
    // their language when we have it, otherwise to neutral data (the
    // invariant culture here; ICU's root locale differs in details).
    let language = normalized.split('-').next().unwrap_or_default();
    Ok(ALL.iter().find(|c| c.name.split('-').next() == Some(language)).copied().unwrap_or(&INVARIANT))
}

/// .NET's culture-name validation in ICU mode: 2 to 85 characters of ASCII
/// letters, digits, `-` and at most one `_`, with a 2-8 letter language
/// subtag.
fn is_valid_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    if name.len() < 2 || name.len() > 85 {
        return false;
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || name.matches('_').count() > 1 {
        return false;
    }
    let language = name.split(['-', '_']).next().unwrap_or_default();
    (2..=8).contains(&language.len()) && language.chars().all(|c| c.is_ascii_alphabetic())
}
