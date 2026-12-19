//! Locale metadata and translations loaded from editable JSON files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock, RwLock};

/// One selectable locale entry loaded from `languages/locales.json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct LocaleOption {
    pub tag: String,
    pub label: String,
    pub currency: String,
    pub decimal_comma: bool,
    pub symbol_first: bool,
}

/// JSON locale metadata. Keep the default locale first in locales.json.
pub static LOCALES: LazyLock<Vec<LocaleOption>> = LazyLock::new(load_locales);
/// Currency choices are maintained independently from interface locales.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct CurrencyOption {
    pub code: String,
    pub name: String,
    pub symbol: String,
}
pub static CURRENCIES: LazyLock<Vec<CurrencyOption>> = LazyLock::new(load_currencies);
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct PricingRegionOption {
    pub country: String,
    pub label: String,
}
pub static PRICING_REGIONS: LazyLock<Vec<PricingRegionOption>> =
    LazyLock::new(load_pricing_regions);
pub const DEFAULT_LOCALE: usize = 0;
pub const DEFAULT_PRICING_COUNTRY: &str = "FR";

type TranslationMap = HashMap<String, HashMap<String, String>>;
static CURRENT_LOCALE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(DEFAULT_LOCALE);
static TRANSLATIONS: OnceLock<RwLock<TranslationMap>> = OnceLock::new();

fn language_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(path) = std::env::var_os("AMETHYS_LANGUAGE_DIR") {
        directories.push(PathBuf::from(path));
    }
    if let Some(directory) = std::env::current_exe()
        .ok()
        .and_then(|executable| executable.canonicalize().ok())
        .and_then(|executable| {
            let parent = executable.parent()?;
            let directory = parent.join("languages").canonicalize().ok()?;
            (directory.is_dir() && directory.starts_with(parent)).then_some(directory)
        })
    {
        directories.push(directory);
    }
    directories.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("languages"));

    let mut unique = Vec::new();
    for directory in directories {
        if !unique.iter().any(|existing| existing == &directory) {
            unique.push(directory);
        }
    }
    unique
}

fn read_language_file(name: &str) -> Option<String> {
    language_directories()
        .into_iter()
        .map(|directory| directory.join(name))
        .find_map(|path| std::fs::read_to_string(path).ok())
}

fn load_locales() -> Vec<LocaleOption> {
    let source = read_language_file("locales.json")
        .unwrap_or_else(|| include_str!("../languages/locales.json").to_owned());
    let document: serde_json::Value = match serde_json::from_str(&source) {
        Ok(document) => document,
        Err(_) => {
            let fallback: serde_json::Value =
                serde_json::from_str(include_str!("../languages/locales.json"))
                    .expect("embedded locale metadata must be valid JSON");
            fallback
        }
    };
    let mut locales = document
        .get("locales")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| serde_json::from_value::<LocaleOption>(entry.clone()).ok())
        .filter(|entry| {
            !entry.tag.trim().is_empty()
                && !entry.label.trim().is_empty()
                && entry.currency.len() == 3
        })
        .collect::<Vec<_>>();

    if locales.is_empty() {
        let fallback: serde_json::Value =
            serde_json::from_str(include_str!("../languages/locales.json"))
                .expect("embedded locale metadata must be valid JSON");
        locales = fallback["locales"]
            .as_array()
            .expect("embedded locales array")
            .iter()
            .filter_map(|entry| serde_json::from_value(entry.clone()).ok())
            .collect();
    }
    locales
}

fn load_currencies() -> Vec<CurrencyOption> {
    let source = read_language_file("currencies.json")
        .unwrap_or_else(|| include_str!("../languages/currencies.json").to_owned());
    let parse = |source: &str| -> Option<Vec<CurrencyOption>> {
        let document: serde_json::Value = serde_json::from_str(source).ok()?;
        if document.get("schema").and_then(serde_json::Value::as_u64) != Some(1) {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        let currencies = document
            .get("currencies")?
            .as_array()?
            .iter()
            .filter_map(|entry| serde_json::from_value::<CurrencyOption>(entry.clone()).ok())
            .filter(|entry| {
                entry.code.len() == 3
                    && entry.code.is_ascii()
                    && entry.code.bytes().all(|byte| byte.is_ascii_uppercase())
                    && !entry.name.trim().is_empty()
                    && !entry.symbol.trim().is_empty()
                    && seen.insert(entry.code.clone())
            })
            .collect::<Vec<_>>();
        (!currencies.is_empty()).then_some(currencies)
    };
    parse(&source)
        .or_else(|| parse(include_str!("../languages/currencies.json")))
        .expect("embedded currency catalogue must be valid JSON")
}

fn load_pricing_regions() -> Vec<PricingRegionOption> {
    let source = read_language_file("pricing-regions.json")
        .unwrap_or_else(|| include_str!("../languages/pricing-regions.json").to_owned());
    let parse = |source: &str| -> Option<Vec<PricingRegionOption>> {
        let doc: serde_json::Value = serde_json::from_str(source).ok()?;
        if doc.get("schema").and_then(serde_json::Value::as_u64) != Some(1) {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        let regions = doc
            .get("regions")?
            .as_array()?
            .iter()
            .filter_map(|v| serde_json::from_value::<PricingRegionOption>(v.clone()).ok())
            .filter(|r| {
                r.country.len() == 2
                    && r.country.is_ascii()
                    && r.country.bytes().all(|b| b.is_ascii_uppercase())
                    && !r.label.trim().is_empty()
                    && seen.insert(r.country.clone())
            })
            .collect::<Vec<_>>();
        (!regions.is_empty()).then_some(regions)
    };
    parse(&source)
        .or_else(|| parse(include_str!("../languages/pricing-regions.json")))
        .expect("embedded pricing-region catalogue must be valid JSON")
}
#[must_use]
pub fn pricing_regions() -> &'static [PricingRegionOption] {
    &PRICING_REGIONS
}
#[must_use]
pub fn pricing_region_index(country: &str) -> Option<usize> {
    PRICING_REGIONS
        .iter()
        .position(|r| r.country.eq_ignore_ascii_case(country.trim()))
}
#[must_use]
pub fn pricing_region_display(country: &str) -> String {
    PRICING_REGIONS
        .iter()
        .find(|r| r.country.eq_ignore_ascii_case(country))
        .map(|r| format!("{} ({})", r.label, r.country))
        .unwrap_or_else(|| country.to_owned())
}

/// Derives the store's pricing country from the selected interface locale and
/// currency. The locale supplies the country when its native currency matches;
/// otherwise the first configured locale using that currency is used. This
/// keeps region selection automatic without pretending that a currency such as
/// EUR uniquely identifies one country.
#[must_use]
pub fn pricing_country_for_preferences(locale_index: usize, currency: &str) -> String {
    let selected = locale(locale_index);
    let country_for = |entry: &LocaleOption| {
        entry
            .tag
            .split('-')
            .nth(1)
            .filter(|country| pricing_region_index(country).is_some())
            .map(str::to_ascii_uppercase)
    };

    if selected.currency.eq_ignore_ascii_case(currency) {
        if let Some(country) = country_for(selected) {
            return country;
        }
    }

    LOCALES
        .iter()
        .find(|entry| entry.currency.eq_ignore_ascii_case(currency))
        .and_then(country_for)
        .unwrap_or_else(|| DEFAULT_PRICING_COUNTRY.to_owned())
}

fn parse_translation_file(path: &Path) -> Option<(String, HashMap<String, String>)> {
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    if stem.is_empty()
        || !stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return None;
    }
    let source = std::fs::read_to_string(path).ok()?;
    let document: serde_json::Value = serde_json::from_str(&source).ok()?;
    if document.get("schema").and_then(serde_json::Value::as_u64) != Some(1) {
        return None;
    }
    let declared_language = document.get("language")?.as_str()?.to_ascii_lowercase();
    if declared_language != stem {
        return None;
    }
    let translations = document.get("translations")?.as_object()?;
    let entries = translations
        .iter()
        .filter_map(|(key, value)| {
            value
                .as_str()
                .filter(|_| !key.is_empty())
                .map(|translation| (key.clone(), translation.to_owned()))
        })
        .collect();
    Some((stem, entries))
}

fn load_translation_catalog() -> TranslationMap {
    let mut catalog = HashMap::new();
    for directory in language_directories() {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            if let Some((language, translations)) = parse_translation_file(&path) {
                catalog.entry(language).or_insert(translations);
            }
        }
    }
    catalog
}

fn translation_catalog() -> &'static RwLock<TranslationMap> {
    TRANSLATIONS.get_or_init(|| RwLock::new(load_translation_catalog()))
}

/// Reloads language JSON files. Called when the user changes the UI language;
/// edited files are also picked up automatically on the next launcher start.
pub fn reload_translations() {
    let mut current = translation_catalog()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *current = load_translation_catalog();
}

/// Returns the locale at `index`, falling back to the first configured locale.
#[must_use]
pub fn locale(index: usize) -> &'static LocaleOption {
    LOCALES
        .get(index)
        .or_else(|| LOCALES.first())
        .expect("at least one locale must be configured")
}

/// Finds a locale by its persisted BCP-47 tag (case-insensitive).
#[must_use]
pub fn locale_index(tag: &str) -> Option<usize> {
    LOCALES
        .iter()
        .position(|entry| entry.tag.eq_ignore_ascii_case(tag.trim()))
}

/// One selector entry per available interface language.
#[must_use]
pub fn language_options() -> Vec<(usize, String)> {
    let mut seen = std::collections::HashSet::new();
    LOCALES
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let code = entry
                .tag
                .split('-')
                .next()
                .unwrap_or(&entry.tag)
                .to_ascii_lowercase();
            if !seen.insert(code) {
                return None;
            }
            Some((
                index,
                entry
                    .label
                    .split(" (")
                    .next()
                    .unwrap_or(&entry.label)
                    .to_owned(),
            ))
        })
        .collect()
}

/// Canonical locale index for a selected interface language. Older settings
/// may contain a regional locale such as `en-CA`; the language selector uses
/// the first configured representative locale for `en`.
#[must_use]
pub fn canonical_language_locale_index(locale_index: usize) -> usize {
    let selected_language = language(locale_index);
    language_options()
        .into_iter()
        .find(|(index, _)| language(*index).eq_ignore_ascii_case(selected_language))
        .map(|(index, _)| index)
        .unwrap_or(DEFAULT_LOCALE)
}

/// Currency choices are loaded independently from the locale list.
#[must_use]
pub fn currency_options() -> Vec<String> {
    CURRENCIES
        .iter()
        .map(|currency| currency.code.clone())
        .collect()
}

#[must_use]
pub fn currency_option_index(currency: &str) -> Option<usize> {
    currency_options()
        .iter()
        .position(|code| code.eq_ignore_ascii_case(currency.trim()))
}

/// Interface language code (`fr`, `en`…) of a locale.
#[must_use]
pub fn language(index: usize) -> &'static str {
    let tag = locale(index).tag.as_str();
    tag.split('-').next().unwrap_or(tag)
}

fn currency_symbol(currency: &str) -> &str {
    CURRENCIES
        .iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(currency))
        .map(|entry| entry.symbol.as_str())
        .unwrap_or(currency)
}

/// Human-readable selector label with an unambiguous ISO code.
#[must_use]
pub fn currency_display(currency: &str) -> String {
    let symbol = currency_symbol(currency);
    // The bundled UI font covers Latin and currency-sign blocks only; a symbol
    // written in another script would be drawn as empty boxes, so the ISO code
    // stands alone in that case.
    let drawable = symbol
        .chars()
        .all(|c| (c as u32) < 0x250 || ('\u{20A0}'..='\u{20BF}').contains(&c));
    if drawable {
        format!("{currency} ({symbol})")
    } else {
        currency.to_owned()
    }
}

pub fn currency_minor_unit_exponent(currency: &str) -> u8 {
    match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}

/// Formats a price in its published currency, without performing conversion.
#[must_use]
pub fn format_price(minor: u64, currency: &str, locale_index: usize) -> String {
    format_price_with_exponent(
        minor,
        currency,
        currency_minor_unit_exponent(currency),
        locale_index,
    )
}

#[must_use]
pub fn format_price_with_exponent(
    minor: u64,
    currency: &str,
    exponent: u8,
    locale_index: usize,
) -> String {
    let entry = locale(locale_index);
    let decimals = usize::from(exponent.min(4));
    let divisor = 10_u64.pow(decimals as u32);
    let whole = minor / divisor;
    let number = if decimals == 0 {
        whole.to_string()
    } else {
        let separator = if entry.decimal_comma { ',' } else { '.' };
        format!(
            "{whole}{separator}{:0width$}",
            minor % divisor,
            width = decimals
        )
    };
    let symbol = currency_symbol(currency);
    // Multi-character symbols written in another script are not reliably
    // readable in a compact price label; use the unambiguous ISO code.
    let symbol = if symbol
        .chars()
        .any(|character| !character.is_ascii() && character.is_alphabetic())
    {
        currency
    } else {
        symbol
    };
    let word_symbol = symbol
        .chars()
        .all(|character| character.is_ascii_alphabetic());
    match (entry.symbol_first, word_symbol) {
        (true, true) => format!("{symbol} {number}"),
        (true, false) => format!("{symbol}{number}"),
        (false, _) => format!("{number} {symbol}"),
    }
}

/// Resolves a UI text id to the selected language, then to French (`fr.json`,
/// the reference catalogue). An unknown id is returned unchanged so a missing
/// entry is visible instead of blank.
#[must_use]
pub fn translate(id: &str, locale_index: usize) -> String {
    let language = language(locale_index);
    let catalog = translation_catalog()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    catalog
        .get(language)
        .and_then(|translations| translations.get(id))
        .or_else(|| {
            catalog
                .get("fr")
                .and_then(|translations| translations.get(id))
        })
        .cloned()
        .unwrap_or_else(|| id.to_owned())
}

/// Sets the locale used by [`t`] and [`tf`] (called once per frame by the app).
pub fn set_current(locale_index: usize) {
    CURRENT_LOCALE.store(locale_index, std::sync::atomic::Ordering::Relaxed);
}

/// Translates `id` in the active UI language.
#[must_use]
pub fn t(id: &str) -> String {
    translate(
        id,
        CURRENT_LOCALE.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Translates `id` in the active UI language and fills `{name}` placeholders.
#[must_use]
pub fn tf(id: &str, values: &[(&str, &str)]) -> String {
    translate_with(
        id,
        CURRENT_LOCALE.load(std::sync::atomic::Ordering::Relaxed),
        values,
    )
}

/// Like [`translate`], then replaces each `{name}` with its value.
#[must_use]
pub fn translate_with(id: &str, locale_index: usize, values: &[(&str, &str)]) -> String {
    let mut text = translate(id, locale_index);
    for (name, value) in values {
        // A value can itself be a text id (an error message passed on as-is).
        let value = translate(value, locale_index);
        text = text.replace(&format!("{{{name}}}"), &value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pricing_country_is_derived_from_locale_and_currency_without_ambiguous_eur_mapping() {
        let french = locale_index("fr-FR").unwrap();
        let english = locale_index("en-US").unwrap();

        assert_eq!(pricing_country_for_preferences(french, "EUR"), "FR");
        assert_eq!(pricing_country_for_preferences(french, "CAD"), "CA");
        assert_eq!(pricing_country_for_preferences(english, "GBP"), "GB");
        assert_eq!(pricing_country_for_preferences(english, "EUR"), "FR");
        assert_eq!(pricing_country_for_preferences(english, "USD"), "US");
    }

    #[test]
    fn currency_minor_units_cover_zero_two_three_and_four_decimal_currencies() {
        for currency in ["JPY", "BIF", "XOF"] {
            assert_eq!(currency_minor_unit_exponent(currency), 0, "{currency}");
        }
        for currency in ["EUR", "USD"] {
            assert_eq!(currency_minor_unit_exponent(currency), 2, "{currency}");
        }
        for currency in ["KWD", "BHD", "IQD"] {
            assert_eq!(currency_minor_unit_exponent(currency), 3, "{currency}");
        }
        for currency in ["CLF", "UYW"] {
            assert_eq!(currency_minor_unit_exponent(currency), 4, "{currency}");
        }
    }

    #[test]
    fn locale_metadata_is_loaded_from_json() {
        assert_eq!(locale(0).tag, "fr-FR");
        assert_eq!(locale_index("en-US"), Some(4));
        assert_eq!(locale_index("xx-YY"), None);
        assert_eq!(locale(usize::MAX).tag, "fr-FR");
        assert!(LOCALES.len() >= 13);
        assert!(CURRENCIES.len() >= 37);
        assert!(currency_option_index("AED").is_some());
        assert!(currency_option_index("ZAR").is_some());
        assert_eq!(currency_display("USD"), "USD (US$)");
        assert_eq!(currency_display("CAD"), "CAD (CA$)");
        assert!(language_options()
            .iter()
            .any(|(_, label)| label == "Français"));
        assert!(language_options()
            .iter()
            .any(|(_, label)| label == "English"));
        assert_eq!(
            canonical_language_locale_index(locale_index("en-CA").unwrap()),
            locale_index("en-US").unwrap()
        );
        assert!(currency_option_index("USD").is_some());
        assert!(currency_option_index("EUR").is_some());
    }

    #[test]
    fn translation_files_are_loaded_and_unknown_keys_fall_back() {
        let en = locale_index("en-US").unwrap();
        let es = locale_index("es-ES").unwrap();
        let de = locale_index("de-DE").unwrap();
        assert_eq!(translate("account.library", en), "Library");
        assert_eq!(translate("account.library", es), "Biblioteca");
        assert_eq!(translate("ui.settings", de), "Einstellungen");
        assert_eq!(
            translate("A key not in the catalogue", en),
            "A key not in the catalogue"
        );
    }

    #[test]
    fn every_language_file_matches_the_french_ids() {
        let languages = ["en", "de", "es", "it", "pt"];
        let read = |code: &str| -> std::collections::BTreeMap<String, String> {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("languages")
                .join(format!("{code}.json"));
            let value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            serde_json::from_value(value["translations"].clone()).unwrap()
        };
        let french = read("fr");
        assert!(french.values().all(|text| !text.trim().is_empty()));
        for code in languages {
            let translated = read(code);
            for id in translated.keys() {
                assert!(french.contains_key(id), "{code}.json: unknown id {id}");
            }
            for id in french.keys() {
                assert!(translated.contains_key(id), "{code}.json: missing id {id}");
            }
        }
    }

    #[test]
    fn catalogue_price_precision_overrides_currency_defaults() {
        let us = locale_index("en-US").unwrap();
        assert_eq!(
            format_price_with_exponent(12345, "KWD", 3, us),
            "KWD 12.345"
        );
        assert_eq!(format_price_with_exponent(12345, "USD", 0, us), "US$12345");
    }

    #[test]
    fn prices_follow_locale_conventions_without_conversion() {
        let fr = locale_index("fr-FR").unwrap();
        let us = locale_index("en-US").unwrap();
        let ch = locale_index("de-CH").unwrap();
        assert_eq!(format_price(5999, "EUR", fr), "59,99 €");
        assert_eq!(format_price(5999, "USD", us), "US$59.99");
        assert_eq!(format_price(5999, "CHF", ch), "CHF 59.99");
        assert_eq!(format_price(5980, "JPY", us), "¥5980");
        assert_eq!(currency_display("EUR"), "EUR (€)");
        // Arabic-script symbols cannot be drawn by the UI font: the code stands alone.
        assert_eq!(currency_display("AED"), "AED");
    }
}
