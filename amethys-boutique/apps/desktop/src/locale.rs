//! Launcher locale: one user choice combining language, country and currency.
//!
//! The user picks a single entry such as « Français (France) — EUR ». The
//! language drives the interface, the country/currency drive price display.
//! Nothing here converts currencies: a price is always shown in the currency
//! it was published in, formatted with the conventions of the chosen locale.

/// One selectable locale entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocaleOption {
    /// BCP-47 tag persisted in the settings file (`fr-FR`, `en-US`…).
    pub tag: &'static str,
    /// Label shown in the selector, in the locale's own language.
    pub label: &'static str,
    /// ISO-4217 currency used by this country.
    pub currency: &'static str,
    /// `59,99` (true) or `59.99` (false).
    pub decimal_comma: bool,
    /// `$59.99` (true) or `59,99 €` (false).
    pub symbol_first: bool,
}

const fn opt(
    tag: &'static str,
    label: &'static str,
    currency: &'static str,
    decimal_comma: bool,
    symbol_first: bool,
) -> LocaleOption {
    LocaleOption {
        tag,
        label,
        currency,
        decimal_comma,
        symbol_first,
    }
}

/// Supported locales. Index 0 is the default.
pub const LOCALES: [LocaleOption; 11] = [
    opt("fr-FR", "Français (France)", "EUR", true, false),
    opt("fr-BE", "Français (Belgique)", "EUR", true, false),
    opt("fr-CH", "Français (Suisse)", "CHF", true, false),
    opt("fr-CA", "Français (Canada)", "CAD", true, false),
    opt("en-US", "English (United States)", "USD", false, true),
    opt("en-GB", "English (United Kingdom)", "GBP", false, true),
    opt("en-CA", "English (Canada)", "CAD", false, true),
    opt("es-ES", "Español (España)", "EUR", true, false),
    opt("es-MX", "Español (México)", "MXN", false, true),
    opt("de-DE", "Deutsch (Deutschland)", "EUR", true, false),
    opt("de-CH", "Deutsch (Schweiz)", "CHF", false, true),
];

pub const DEFAULT_LOCALE: usize = 0;

/// Returns the locale at `index`, falling back to the default.
#[must_use]
pub fn locale(index: usize) -> &'static LocaleOption {
    LOCALES.get(index).unwrap_or(&LOCALES[DEFAULT_LOCALE])
}

/// Finds a locale by its persisted tag (case-insensitive).
#[must_use]
pub fn locale_index(tag: &str) -> Option<usize> {
    LOCALES
        .iter()
        .position(|entry| entry.tag.eq_ignore_ascii_case(tag.trim()))
}

/// Selector label, e.g. `Français (France) — EUR`.
#[must_use]
pub fn locale_display(index: usize) -> String {
    let entry = locale(index);
    format!("{} — {}", entry.label, entry.currency)
}

/// Interface language code (`fr`, `en`…) of a locale.
#[must_use]
pub fn language(index: usize) -> &'static str {
    let tag = locale(index).tag;
    tag.split('-').next().unwrap_or(tag)
}

fn currency_symbol(currency: &str) -> &str {
    match currency {
        "EUR" => "€",
        "USD" | "CAD" | "MXN" => "$",
        "GBP" => "£",
        "JPY" => "¥",
        other => other,
    }
}

fn currency_decimals(currency: &str) -> usize {
    match currency {
        "JPY" | "KRW" | "CLP" | "ISK" | "VND" => 0,
        "BHD" | "KWD" | "OMR" | "JOD" | "TND" => 3,
        _ => 2,
    }
}

/// Formats an amount expressed in the currency's minor unit with the
/// conventions of the chosen locale. The currency itself is never converted.
#[must_use]
pub fn format_price(minor: u64, currency: &str, locale_index: usize) -> String {
    let entry = locale(locale_index);
    let decimals = currency_decimals(currency);
    let divisor = 10_u64.pow(decimals as u32);
    let whole = minor / divisor;
    let number = if decimals == 0 {
        whole.to_string()
    } else {
        let sep = if entry.decimal_comma { ',' } else { '.' };
        format!("{whole}{sep}{:0width$}", minor % divisor, width = decimals)
    };
    let symbol = currency_symbol(currency);
    let word_symbol = symbol.chars().all(|c| c.is_ascii_alphabetic());
    match (entry.symbol_first, word_symbol) {
        (true, true) => format!("{symbol} {number}"),
        (true, false) => format!("{symbol}{number}"),
        (false, _) => format!("{number} {symbol}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_round_trips() {
        for (index, entry) in LOCALES.iter().enumerate() {
            assert_eq!(locale_index(entry.tag), Some(index));
        }
        assert_eq!(locale_index("xx-YY"), None);
        assert_eq!(locale(999).tag, "fr-FR");
    }

    #[test]
    fn prices_follow_locale_conventions_without_conversion() {
        let fr = locale_index("fr-FR").unwrap();
        let us = locale_index("en-US").unwrap();
        let ch = locale_index("de-CH").unwrap();
        assert_eq!(format_price(5999, "EUR", fr), "59,99 €");
        assert_eq!(format_price(5999, "USD", us), "$59.99");
        assert_eq!(format_price(5999, "CHF", ch), "CHF 59.99");
        assert_eq!(format_price(5980, "JPY", us), "¥5980");
        assert_eq!(locale_display(fr), "Français (France) — EUR");
    }
}
