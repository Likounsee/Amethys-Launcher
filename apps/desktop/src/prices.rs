//! Price slots ("emplacements de prix") shown by the store and product pages.
//!
//! Every price area of the UI reads a [`PriceSlot`]. Slots prefer source-verified
//! regional catalogue snapshots for the selected country, then verified offers
//! in the preferred currency, and finally a clearly labelled original currency.
//! Everything else is [`PriceState::Unavailable`]; no price is invented.
//!
//! [`PriceProvider`] remains the integration point for a future live price
//! source. The current default provider never fabricates or converts a price.

use amethys_ipc::{IpcCatalogPrice, IpcCatalogPromotion};
use serde::Deserialize;
use std::sync::OnceLock;

use crate::locale::{locale, LocaleOption};

/// Whether a slot holds a real price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceState {
    /// No source connected or no price known for this region yet.
    Unavailable,
    /// A verified price with its provenance.
    Available,
    /// The verified source explicitly reports a zero-price/free listing.
    Free,
}

/// Everything a price area can display. Optional fields stay empty slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceSlot {
    pub state: PriceState,
    /// Price to pay, in the currency's minor unit.
    pub current_minor: Option<u64>,
    /// Regular price when `current_minor` is discounted.
    pub regular_minor: Option<u64>,
    /// ISO-4217 currency of the amounts (requested currency when unavailable).
    pub currency: String,
    /// Decimal precision declared by the source for this amount.
    pub minor_unit_exponent: u8,
    /// Present only for standard regional prices; promotions may not carry country metadata.
    pub region_country: Option<String>,
    /// Store that publishes the price.
    pub store: Option<String>,
    /// Date the price was last verified (ISO-8601).
    pub checked_at: Option<String>,
    /// End of the promotion, when known (ISO-8601).
    pub valid_until: Option<String>,
    /// True only for opt-in local preview fixtures; never a production quote.
    pub simulated: bool,
}

impl PriceSlot {
    /// Empty slot expecting the requested currency.
    #[must_use]
    pub fn unavailable(currency: &str) -> Self {
        Self {
            state: PriceState::Unavailable,
            current_minor: None,
            regular_minor: None,
            currency: currency.to_owned(),
            minor_unit_exponent: crate::locale::currency_minor_unit_exponent(currency),
            region_country: None,
            store: None,
            checked_at: None,
            valid_until: None,
            simulated: false,
        }
    }

    #[must_use]
    pub fn from_promotion(promotion: &IpcCatalogPromotion) -> Self {
        Self {
            state: if promotion.current_price_minor == 0 {
                PriceState::Free
            } else {
                PriceState::Available
            },
            current_minor: Some(promotion.current_price_minor),
            regular_minor: Some(promotion.regular_price_minor),
            currency: promotion.currency.clone(),
            minor_unit_exponent: crate::locale::currency_minor_unit_exponent(&promotion.currency),
            region_country: None,
            store: Some(promotion.store.clone()),
            checked_at: Some(promotion.checked_at.clone()),
            valid_until: Some(promotion.valid_until.clone()),
            simulated: false,
        }
    }

    #[must_use]
    pub fn from_catalog_price(price: &IpcCatalogPrice) -> Self {
        Self {
            state: if price.current_price_minor == 0 {
                PriceState::Free
            } else {
                PriceState::Available
            },
            current_minor: Some(price.current_price_minor),
            regular_minor: price.regular_price_minor,
            currency: price.currency.clone(),
            minor_unit_exponent: price.minor_unit_exponent,
            region_country: Some(price.region_country.clone()),
            store: Some(price.store.clone()),
            checked_at: Some(price.checked_at.clone()),
            valid_until: None,
            simulated: false,
        }
    }

    #[must_use]
    pub fn is_available(&self) -> bool {
        self.is_free() || (self.state == PriceState::Available && self.current_minor.is_some())
    }

    #[must_use]
    pub fn is_free(&self) -> bool {
        self.state == PriceState::Free
    }

    /// Discount in percent, when both prices are known.
    #[must_use]
    pub fn discount_percent(&self) -> Option<u64> {
        match (self.current_minor, self.regular_minor) {
            (Some(current), Some(regular)) if regular > current && regular > 0 => {
                let discount = (u128::from(regular - current) * 100 + u128::from(regular) / 2)
                    / u128::from(regular);
                Some(discount.min(100) as u64)
            }
            _ => None,
        }
    }
}

/// Selects a standard price published for the requested country. A preferred
/// currency match wins; otherwise the country's published currency is used
/// without conversion. Prices from other countries are never considered.
#[must_use]
pub fn regional_best_price(
    amethys_id: u64,
    prices: &[IpcCatalogPrice],
    country: &str,
    preferred_currency: &str,
    locale_index: usize,
) -> PriceSlot {
    let request_locale = locale(locale_index);
    if let Some(slot) = preview_price(&PriceRequest {
        amethys_id,
        store: None,
        locale: request_locale,
        country,
        preferred_currency,
    }) {
        return slot;
    }
    // IPC is a trust boundary: never display an amount with a precision that
    // contradicts its ISO currency, even if an upstream cache is malformed.
    let regional = prices.iter().filter(|price| {
        price.region_country.eq_ignore_ascii_case(country)
            && price.minor_unit_exponent
                == crate::locale::currency_minor_unit_exponent(&price.currency)
    });
    let selected = regional
        .clone()
        .filter(|price| price.currency.eq_ignore_ascii_case(preferred_currency))
        .min_by_key(|price| price.current_price_minor)
        .or_else(|| {
            regional.min_by(|a, b| {
                a.currency
                    .cmp(&b.currency)
                    .then_with(|| a.current_price_minor.cmp(&b.current_price_minor))
            })
        });
    selected
        .map(PriceSlot::from_catalog_price)
        .unwrap_or_else(|| PriceSlot::unavailable(preferred_currency))
}

/// Selects a store-specific standard price from the requested country only.
#[must_use]
pub fn regional_store_price(
    amethys_id: u64,
    prices: &[IpcCatalogPrice],
    store: &str,
    country: &str,
    preferred_currency: &str,
    locale_index: usize,
) -> PriceSlot {
    let request_locale = locale(locale_index);
    if let Some(slot) = preview_price(&PriceRequest {
        amethys_id,
        store: Some(store),
        locale: request_locale,
        country,
        preferred_currency,
    }) {
        return slot;
    }
    // Apply the same currency/precision guard to store-specific rows.
    let regional = prices.iter().filter(|price| {
        price.store.eq_ignore_ascii_case(store)
            && price.region_country.eq_ignore_ascii_case(country)
            && price.minor_unit_exponent
                == crate::locale::currency_minor_unit_exponent(&price.currency)
    });
    let selected = regional
        .clone()
        .filter(|price| price.currency.eq_ignore_ascii_case(preferred_currency))
        .min_by_key(|price| price.current_price_minor)
        .or_else(|| {
            regional.min_by(|a, b| {
                a.currency
                    .cmp(&b.currency)
                    .then_with(|| a.current_price_minor.cmp(&b.current_price_minor))
            })
        });
    selected
        .map(PriceSlot::from_catalog_price)
        .unwrap_or_else(|| PriceSlot::unavailable(preferred_currency))
}

/// What a provider is asked for.
#[derive(Debug, Clone, Copy)]
pub struct PriceRequest<'a> {
    pub amethys_id: u64,
    /// Store identifier (`steam`, `epic-games`…) or `None` for the best price.
    pub store: Option<&'a str>,
    pub locale: &'a LocaleOption,
    /// ISO-3166 country selected for price lookup.
    pub country: &'a str,
    /// Currency selected independently from the interface language.
    pub preferred_currency: &'a str,
}

/// Common contract for real storefront adapters and the isolated preview provider.
pub trait PriceProvider {
    fn price(&self, request: &PriceRequest<'_>) -> PriceSlot;
}

/// Production default: no live storefront adapter is authorized/connected yet.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPriceProvider;

impl PriceProvider for NoPriceProvider {
    fn price(&self, request: &PriceRequest<'_>) -> PriceSlot {
        PriceSlot::unavailable(request.preferred_currency)
    }
}

#[derive(Debug, Deserialize)]
struct DemoPrice {
    amethys_id: u64,
    store: String,
    country: String,
    currency: String,
    minor_unit_exponent: u8,
    current_minor: u64,
    regular_minor: Option<u64>,
    valid_until: Option<String>,
}

static DEMO_PRICES: OnceLock<Vec<DemoPrice>> = OnceLock::new();

fn demo_prices() -> &'static [DemoPrice] {
    DEMO_PRICES.get_or_init(|| {
        serde_json::from_str(include_str!("../../../doc/fixtures/demo-prices-v1.json"))
            .unwrap_or_default()
    })
}

/// Fixture-backed provider used only when AMETHYS_PRICE_MODE=demo is explicitly set.
/// Fixtures are compiled into the desktop binary and never enter the public catalogue.
#[derive(Debug, Clone, Copy, Default)]
pub struct DemoPriceProvider;

impl PriceProvider for DemoPriceProvider {
    fn price(&self, request: &PriceRequest<'_>) -> PriceSlot {
        let selected = demo_prices()
            .iter()
            .filter(|entry| {
                (entry.amethys_id == 0 || entry.amethys_id == request.amethys_id)
                    && entry.country.eq_ignore_ascii_case(request.country)
                    && entry.minor_unit_exponent
                        == crate::locale::currency_minor_unit_exponent(&entry.currency)
                    && request
                        .store
                        .is_none_or(|store| entry.store.eq_ignore_ascii_case(store))
            })
            .filter(|entry| {
                entry
                    .currency
                    .eq_ignore_ascii_case(request.preferred_currency)
            })
            .min_by_key(|entry| entry.current_minor);

        let Some(entry) = selected else {
            return PriceSlot::unavailable(request.preferred_currency);
        };
        PriceSlot {
            state: if entry.current_minor == 0 {
                PriceState::Free
            } else {
                PriceState::Available
            },
            current_minor: Some(entry.current_minor),
            regular_minor: entry.regular_minor,
            currency: entry.currency.clone(),
            minor_unit_exponent: entry.minor_unit_exponent,
            region_country: Some(entry.country.clone()),
            store: Some(entry.store.clone()),
            checked_at: None,
            valid_until: entry.valid_until.clone(),
            simulated: true,
        }
    }
}

fn request_country(locale: &LocaleOption) -> &str {
    locale.tag.rsplit('-').next().unwrap_or("FR")
}

/// Explicit opt-in; production remains unavailable unless a real provider is wired.
fn preview_price(request: &PriceRequest<'_>) -> Option<PriceSlot> {
    if std::env::var("AMETHYS_PRICE_MODE").is_ok_and(|mode| mode == "demo") {
        Some(DemoPriceProvider.price(request))
    } else {
        None
    }
}

/// Provider used by production pages until an authorized live adapter exists.
pub const ACTIVE_PROVIDER: NoPriceProvider = NoPriceProvider;

/// Best price for a Store card: prefer a verified snapshot for the selected
/// country, then fall back to the same verified promotion policy as details.
#[must_use]
pub fn best_price_with_regional(
    amethys_id: u64,
    prices: &[IpcCatalogPrice],
    promotions: &[IpcCatalogPromotion],
    country: &str,
    preferred_currency: &str,
    locale_index: usize,
) -> PriceSlot {
    let request_locale = locale(locale_index);
    if let Some(slot) = preview_price(&PriceRequest {
        amethys_id,
        store: None,
        locale: request_locale,
        country,
        preferred_currency,
    }) {
        return slot;
    }
    let regional = regional_best_price(
        amethys_id,
        prices,
        country,
        preferred_currency,
        locale_index,
    );
    if regional.is_available() {
        regional
    } else {
        best_price(amethys_id, promotions, preferred_currency, locale_index)
    }
}

/// Best known price for a game: the cheapest verified promotion in the
/// preferred currency, or a clearly labelled original-currency offer.
#[must_use]
pub fn best_price(
    amethys_id: u64,
    promotions: &[IpcCatalogPromotion],
    preferred_currency: &str,
    locale_index: usize,
) -> PriceSlot {
    let request_locale = locale(locale_index);
    if let Some(slot) = preview_price(&PriceRequest {
        amethys_id,
        store: None,
        locale: request_locale,
        country: request_country(request_locale),
        preferred_currency,
    }) {
        return slot;
    }
    let preferred = promotions
        .iter()
        .filter(|p| p.currency.eq_ignore_ascii_case(preferred_currency))
        .min_by_key(|p| p.current_price_minor);
    // Never compare nominal amounts across different currencies.
    let fallback = promotions.iter().min_by(|a, b| {
        a.currency
            .cmp(&b.currency)
            .then_with(|| a.store.cmp(&b.store))
            .then_with(|| a.current_price_minor.cmp(&b.current_price_minor))
    });
    if let Some(promotion) = preferred.or(fallback) {
        return PriceSlot::from_promotion(promotion);
    }
    ACTIVE_PROVIDER.price(&PriceRequest {
        amethys_id,
        store: None,
        locale: locale(locale_index),
        country: request_country(locale(locale_index)),
        preferred_currency,
    })
}

/// Select the preview fixture before any published regional observation.
/// This keeps a demo screen isolated from real catalogue prices.
fn preview_or_regional(preview: Option<PriceSlot>, regional: PriceSlot) -> Option<PriceSlot> {
    preview.or_else(|| regional.is_available().then_some(regional))
}

/// Price slot of one store row, preferring the selected region and respecting
/// the same preview-over-production isolation as the main price card.
#[must_use]
pub fn store_price_with_regional(
    amethys_id: u64,
    prices: &[IpcCatalogPrice],
    store: &str,
    promotions: &[IpcCatalogPromotion],
    preferred_currency: &str,
    country: &str,
    locale_index: usize,
) -> PriceSlot {
    let request_locale = locale(locale_index);
    let preview = preview_price(&PriceRequest {
        amethys_id,
        store: Some(store),
        locale: request_locale,
        country,
        preferred_currency,
    });
    let regional = regional_store_price(
        amethys_id,
        prices,
        store,
        country,
        preferred_currency,
        locale_index,
    );
    if let Some(slot) = preview_or_regional(preview, regional) {
        return slot;
    }
    store_price(
        amethys_id,
        store,
        promotions,
        preferred_currency,
        country,
        locale_index,
    )
}

/// Price slot of one store row on the product page.
#[must_use]
pub fn store_price(
    amethys_id: u64,
    store: &str,
    promotions: &[IpcCatalogPromotion],
    preferred_currency: &str,
    country: &str,
    locale_index: usize,
) -> PriceSlot {
    let request_locale = locale(locale_index);
    if let Some(slot) = preview_price(&PriceRequest {
        amethys_id,
        store: Some(store),
        locale: request_locale,
        country,
        preferred_currency,
    }) {
        return slot;
    }
    let entries = promotions
        .iter()
        .filter(|p| p.store.eq_ignore_ascii_case(store))
        .collect::<Vec<_>>();
    let preferred = entries
        .iter()
        .copied()
        .filter(|p| p.currency.eq_ignore_ascii_case(preferred_currency))
        .min_by_key(|p| p.current_price_minor);
    let fallback = entries.into_iter().min_by(|a, b| {
        a.currency
            .cmp(&b.currency)
            .then_with(|| a.current_price_minor.cmp(&b.current_price_minor))
    });
    if let Some(promotion) = preferred.or(fallback) {
        return PriceSlot::from_promotion(promotion);
    }
    ACTIVE_PROVIDER.price(&PriceRequest {
        amethys_id,
        store: Some(store),
        locale: locale(locale_index),
        country,
        preferred_currency,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn promo(store: &str, current: u64, regular: u64, currency: &str) -> IpcCatalogPromotion {
        IpcCatalogPromotion {
            promotion_id: format!("{store}-{current}"),
            store: store.into(),
            external_id: "1".into(),
            current_price_minor: current,
            regular_price_minor: regular,
            currency: currency.into(),
            valid_from: "2026-01-01T00:00:00Z".into(),
            valid_until: "2026-02-01T00:00:00Z".into(),
            checked_at: "2026-01-02T00:00:00Z".into(),
            source_url: "https://store.example/game".into(),
        }
    }

    fn regional_price(
        store: &str,
        country: &str,
        amount: u64,
        currency: &str,
        exponent: u8,
    ) -> IpcCatalogPrice {
        IpcCatalogPrice {
            price_id: format!("{store}-{country}-{currency}"),
            store: store.into(),
            external_id: "1".into(),
            region_country: country.into(),
            currency: currency.into(),
            current_price_minor: amount,
            regular_price_minor: Some(amount * 2),
            minor_unit_exponent: exponent,
            checked_at: "2026-01-02T00:00:00Z".into(),
            source: "official-store".into(),
            source_url: "https://store.example/game".into(),
        }
    }

    #[test]
    fn demo_provider_returns_only_fixture_data_and_marks_it_simulated() {
        let request = PriceRequest {
            amethys_id: 42,
            store: Some("steam"),
            locale: locale(0),
            country: "FR",
            preferred_currency: "EUR",
        };
        let slot = DemoPriceProvider.price(&request);
        assert!(slot.is_available());
        assert!(slot.simulated);
        assert_eq!(slot.store.as_deref(), Some("steam"));
        assert_eq!(slot.region_country.as_deref(), Some("FR"));
        assert_eq!(slot.current_minor, Some(1_999));
    }

    #[test]
    fn demo_provider_covers_multiple_regions_and_currency_precisions() {
        for (country, currency, exponent, amount) in [
            ("FR", "EUR", 2, 1_999),
            ("US", "USD", 2, 1_999),
            ("GB", "GBP", 2, 1_599),
            ("JP", "JPY", 0, 1_200),
            ("CL", "CLP", 0, 2_500),
        ] {
            let request = PriceRequest {
                amethys_id: 42,
                store: Some("steam"),
                locale: locale(0),
                country,
                preferred_currency: currency,
            };
            let slot = DemoPriceProvider.price(&request);
            assert!(slot.is_available(), "{country}/{currency}");
            assert!(slot.simulated, "{country}/{currency}");
            assert_eq!(slot.minor_unit_exponent, exponent, "{currency}");
            assert_eq!(slot.current_minor, Some(amount), "{country}/{currency}");
        }
    }

    #[test]
    fn demo_provider_does_not_cross_country_or_currency_boundaries() {
        for (country, currency) in [("DE", "EUR"), ("US", "EUR"), ("US", "USD")] {
            let request = PriceRequest {
                amethys_id: 42,
                store: Some("steam"),
                locale: locale(0),
                country,
                preferred_currency: currency,
            };
            let slot = DemoPriceProvider.price(&request);
            let expected_available = country == "US" && currency == "USD";
            assert_eq!(
                slot.is_available(),
                expected_available,
                "unexpected availability for {country}/{currency}"
            );
            assert_eq!(slot.simulated, expected_available);
        }
    }

    #[test]
    fn demo_preview_takes_precedence_over_a_real_regional_store_price() {
        let real = PriceSlot::from_catalog_price(&regional_price("steam", "FR", 5_999, "EUR", 2));
        let demo = DemoPriceProvider.price(&PriceRequest {
            amethys_id: 42,
            store: Some("steam"),
            locale: locale(0),
            country: "FR",
            preferred_currency: "EUR",
        });

        let selected = preview_or_regional(Some(demo), real).expect("demo price is available");
        assert!(selected.simulated);
        assert_eq!(selected.current_minor, Some(1_999));
    }

    #[test]
    fn best_price_prefers_selected_region_then_falls_back_to_verified_promotions() {
        let prices = [regional_price("steam", "FR", 5_999, "EUR", 2)];
        let promotions = [promo("gog", 1_999, 3_999, "EUR")];

        let regional = best_price_with_regional(1, &prices, &promotions, "FR", "EUR", 0);
        assert_eq!(regional.current_minor, Some(5_999));
        assert_eq!(regional.region_country.as_deref(), Some("FR"));
        assert_eq!(regional.store.as_deref(), Some("steam"));

        let fallback = best_price_with_regional(1, &prices, &promotions, "DE", "EUR", 0);
        assert_eq!(fallback.current_minor, Some(1_999));
        assert_eq!(fallback.store.as_deref(), Some("gog"));
        assert_eq!(fallback.region_country, None);

        let unavailable = best_price_with_regional(1, &[], &[], "DE", "EUR", 0);
        assert!(!unavailable.is_available());
    }

    #[test]
    fn discount_percent_does_not_overflow_for_large_valid_prices() {
        let slot = PriceSlot {
            state: PriceState::Available,
            current_minor: Some(1),
            regular_minor: Some(u64::MAX),
            currency: "EUR".into(),
            minor_unit_exponent: 2,
            region_country: Some("FR".into()),
            store: Some("steam".into()),
            checked_at: None,
            valid_until: None,
            simulated: false,
        };
        assert_eq!(slot.discount_percent(), Some(100));
    }

    #[test]
    fn regional_prices_never_cross_country_boundaries_and_keep_source_precision() {
        let prices = [
            regional_price("steam", "FR", 5999, "EUR", 2),
            regional_price("gog", "FR", 5499, "EUR", 2),
            regional_price("steam", "US", 4999, "USD", 2),
            regional_price("steam", "FR", 12345, "KWD", 3),
        ];

        let preferred = regional_best_price(1, &prices, "FR", "EUR", 0);
        assert_eq!(preferred.current_minor, Some(5499));
        assert_eq!(preferred.region_country.as_deref(), Some("FR"));
        assert_eq!(preferred.store.as_deref(), Some("gog"));

        let local_currency_fallback = regional_best_price(1, &prices, "US", "EUR", 0);
        assert_eq!(local_currency_fallback.current_minor, Some(4999));
        assert_eq!(local_currency_fallback.currency, "USD");
        assert_eq!(
            local_currency_fallback.region_country.as_deref(),
            Some("US")
        );

        let absent_region = regional_best_price(1, &prices, "GB", "GBP", 0);
        assert!(!absent_region.is_available());
        assert_eq!(absent_region.region_country, None);

        let store = regional_store_price(1, &prices, "steam", "FR", "EUR", 0);
        assert_eq!(store.current_minor, Some(5999));
        assert_eq!(store.minor_unit_exponent, 2);
        let kwd = regional_store_price(1, &prices, "steam", "FR", "KWD", 0);
        assert_eq!(kwd.minor_unit_exponent, 3);
    }

    #[test]
    fn regional_price_selection_rejects_currency_precision_mismatches() {
        let invalid = [
            regional_price("steam", "FR", 500, "JPY", 2),
            regional_price("gog", "FR", 600, "KWD", 2),
            regional_price("epic", "FR", 700, "EUR", 3),
        ];

        assert!(!regional_best_price(1, &invalid, "FR", "EUR", 0).is_available());
        assert!(!regional_store_price(1, &invalid, "steam", "FR", "JPY", 0).is_available());

        let mut valid = invalid.to_vec();
        valid.push(regional_price("steam", "FR", 800, "JPY", 0));
        let selected = regional_best_price(1, &valid, "FR", "JPY", 0);
        assert_eq!(selected.current_minor, Some(800));
        assert_eq!(selected.minor_unit_exponent, 0);
    }

    #[test]
    fn verified_zero_price_is_displayed_as_free() {
        let promotion = promo("steam", 0, 1_000, "EUR");
        let promotion_slot = PriceSlot::from_promotion(&promotion);
        assert!(promotion_slot.is_free());
        assert!(promotion_slot.is_available());

        let mut price = regional_price("steam", "FR", 0, "EUR", 2);
        price.regular_price_minor = None;
        let price_slot = PriceSlot::from_catalog_price(&price);
        assert!(price_slot.is_free());
        assert!(price_slot.is_available());
    }

    #[test]
    fn promotion_slots_preserve_zero_two_three_and_four_decimal_precision() {
        for (currency, exponent) in [("JPY", 0), ("EUR", 2), ("KWD", 3), ("CLF", 4)] {
            let promotion = promo("steam", 1234, 5678, currency);
            let slot = PriceSlot::from_promotion(&promotion);
            assert_eq!(slot.minor_unit_exponent, exponent, "{currency}");
        }
    }

    #[test]
    fn no_data_means_an_empty_slot_never_a_fake_price() {
        let slot = best_price(1, &[], "EUR", 0);
        assert!(!slot.is_available());
        assert_eq!(slot.currency, "EUR");
        assert_eq!(slot.current_minor, None);
        let cad = best_price(1, &[], "CAD", crate::locale::locale_index("en-US").unwrap());
        assert_eq!(cad.currency, "CAD");
    }

    #[test]
    fn best_price_uses_exact_currency_and_never_compares_nominal_amounts() {
        let promotions = [
            promo("steam", 1999, 3999, "USD"),
            promo("gog", 2499, 3999, "EUR"),
            promo("epic", 2199, 3999, "EUR"),
        ];
        assert_eq!(
            best_price(1, &promotions, "EUR", 0).store.as_deref(),
            Some("epic")
        );
        assert_eq!(best_price(1, &promotions, "USD", 0).currency, "USD");
        assert_eq!(best_price(1, &promotions, "GBP", 0).currency, "EUR");
        assert!(!store_price(1, "missing", &promotions, "EUR", "FR", 0).is_available());
    }

    #[test]
    fn store_price_falls_back_to_the_official_original_currency() {
        let promotions = [
            promo("steam", 1999, 3999, "USD"),
            promo("steam", 2499, 3999, "EUR"),
        ];
        assert_eq!(
            store_price(1, "steam", &promotions, "EUR", "FR", 0).currency,
            "EUR"
        );
        assert_eq!(
            store_price(1, "steam", &promotions, "GBP", "FR", 0).currency,
            "EUR"
        );
    }
}
