//! Currency codes: the ISO 4217 [`Currency`].

use std::fmt;
use std::str::FromStr;

use crate::core::vocabulary::VocabularyParseError;
use crate::statics::calendars::BusinessCenter;

/// An ISO 4217 currency code (three uppercase ASCII letters).
///
/// The code is stored inline as the three bytes it is, not in a heap allocation:
/// [`Currency::new`] is the only constructor in code and it validates the shape
/// (a derived `Deserialize` reads the three bytes as stored). That makes
/// `Currency` `Copy` and
/// makes naming a trade's currency free: no heap allocation per pricing call,
/// and a book valuation makes one call per trade.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Currency([u8; 3]);

impl fmt::Debug for Currency {
    /// Print the three-letter code, for example `Currency("USD")`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Currency").field(&self.code()).finish()
    }
}

/// The shape a currency code must have, named on rejection.
///
/// ISO 4217 has some 180 codes and listing them would bury the correction.
/// Nearly every rejection here is a case mistake (`"usd"`), so the message
/// states the form rather than enumerating the space.
const CURRENCY_FORM: &str = "a three-letter ISO 4217 code in upper case, such as USD";

impl Currency {
    /// Constructs a currency from an ISO 4217 code, validating its shape.
    ///
    /// # Errors
    ///
    /// [`VocabularyParseError`] naming the accepted form when `code` is not
    /// exactly three ASCII uppercase letters. The shape is all that is checked:
    /// a well-formed code naming no real currency is accepted, because this
    /// type is a validated three-byte code and not a registry.
    pub fn new(code: &str) -> Result<Self, VocabularyParseError> {
        let bytes = code.as_bytes();
        if bytes.len() == 3 && bytes.iter().all(u8::is_ascii_uppercase) {
            Ok(Currency([bytes[0], bytes[1], bytes[2]]))
        } else {
            Err(VocabularyParseError::of_form(
                "currency code",
                code,
                CURRENCY_FORM,
            ))
        }
    }

    /// The ISO 4217 code.
    ///
    /// The three bytes are uppercase ASCII by construction; the conversion to
    /// `&str` is the checked one, so this accessor needs no `unsafe`.
    ///
    /// # Panics
    ///
    /// Never in practice. The bytes were validated as ASCII uppercase by
    /// [`new`](Self::new), so the UTF-8 check above cannot fail; a panic here
    /// would mean a `Currency` was built bypassing its only constructor.
    pub fn code(&self) -> &str {
        std::str::from_utf8(&self.0).expect("currency bytes are validated ASCII")
    }

    /// The code's three bytes: validated ASCII, so they order exactly as
    /// [`code`](Self::code) does, without checking the text again.
    pub(crate) fn code_bytes(&self) -> &[u8; 3] {
        &self.0
    }

    /// This currency's default settlement [`BusinessCenter`], or `None` if the
    /// currency has no modelled center. Supplies the calendar for currencies in
    /// the fallback (unlisted-pair) path; listed pairs use their explicit
    /// calendar expression in [`FxIndex`](crate::statics::indices::fx::FxIndex).
    pub fn settlement_center(&self) -> Option<BusinessCenter> {
        REGISTERED
            .iter()
            .find(|(currency, _)| currency == self)
            .map(|(_, center)| *center)
    }

    /// Every currency the library registers a settlement center for, in the
    /// table's order. Each is also a constant: `Currency::USD`.
    pub fn registered() -> impl Iterator<Item = Currency> {
        REGISTERED.iter().map(|(currency, _)| *currency)
    }

    /// A currency from three bytes the table below spells: upper-case ASCII
    /// letters, checked where each constant is built.
    const fn registered_code(code: &str) -> Currency {
        let bytes = code.as_bytes();
        assert!(bytes.len() == 3, "a currency code is three letters");
        assert!(
            bytes[0].is_ascii_uppercase()
                && bytes[1].is_ascii_uppercase()
                && bytes[2].is_ascii_uppercase(),
            "a currency code is upper-case ASCII"
        );
        Currency([bytes[0], bytes[1], bytes[2]])
    }
}

/// The registered currencies, one line each: the code and the center it
/// settles on. The constants, [`Currency::registered`] and
/// [`Currency::settlement_center`] are all written from this one table, so a
/// currency added here has its constant and its center together.
macro_rules! registered_currencies {
    ($($code:ident => $center:ident,)+) => {
        impl Currency {
            $(
                #[doc = concat!("`", stringify!($code), "`, settling on [`BusinessCenter::", stringify!($center), "`].")]
                pub const $code: Currency = Currency::registered_code(stringify!($code));
            )+
        }

        const REGISTERED: &[(Currency, BusinessCenter)] = &[
            $((Currency::$code, BusinessCenter::$center),)+
        ];
    };
}

registered_currencies! {
    USD => Usny,
    EUR => Euta,
    GBP => Gblo,
    JPY => Jpto,
    CHF => Chzu,
    CAD => Cato,
    AUD => Ausy,
    NZD => Nzbd,
    SEK => Sest,
    NOK => Noos,
    DKK => Dkco,
    SGD => Sgsi,
    HKD => Hkhk,
    INR => Inmu,
    KRW => Krse,
    CZK => Czpr,
    HUF => Hubu,
    PLN => Plwa,
    THB => Thba,
    TRY => Tris,
    CLP => Clsa,
    BRL => Brbd,
    CNY => Cnsh,
    // Offshore renminbi settles against the Hong Kong calendar.
    CNH => Hkhk,
    MXN => Mxmc,
    ZAR => Zajo,
    SAR => Sari,
    ILS => Ilta,
    ARS => Arba,
    BWP => Bwga,
    IDR => Idja,
    ISK => Isre,
    RON => Robu,
    TWD => Twta,
    UAH => Uaki,
    EGP => Egca,
    NGN => Ngla,
}

impl FromStr for Currency {
    type Err = VocabularyParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Currency::new(s)
    }
}

impl TryFrom<&str> for Currency {
    type Error = VocabularyParseError;

    /// As [`Currency::new`]: `"USD".try_into()`.
    fn try_from(code: &str) -> Result<Self, Self::Error> {
        Currency::new(code)
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ccy(s: &str) -> Currency {
        Currency::new(s).unwrap()
    }

    #[test]
    fn currency_parse_and_reject() {
        assert_eq!(ccy("USD").code(), "USD");
        assert_eq!("EUR".parse::<Currency>().unwrap(), ccy("EUR"));
        assert!(Currency::new("usd").is_err());
        assert!(Currency::new("US").is_err());
        assert!(Currency::new("DOLLAR").is_err());
    }

    #[test]
    fn settlement_center_per_currency() {
        assert_eq!(ccy("USD").settlement_center(), Some(BusinessCenter::Usny));
        assert_eq!(ccy("EUR").settlement_center(), Some(BusinessCenter::Euta));
        assert_eq!(ccy("GBP").settlement_center(), Some(BusinessCenter::Gblo));
        assert_eq!(ccy("ZZZ").settlement_center(), None);
    }

    #[test]
    fn shipped_calendar_currencies_have_centers() {
        // Every currency whose jurisdiction calendar ships as a BusinessCenter
        // resolves a settlement center, and that center's calendar resolves
        // from the registry.
        let expected = [
            ("ARS", BusinessCenter::Arba),
            ("BWP", BusinessCenter::Bwga),
            ("IDR", BusinessCenter::Idja),
            ("ISK", BusinessCenter::Isre),
            ("RON", BusinessCenter::Robu),
            ("TWD", BusinessCenter::Twta),
            ("UAH", BusinessCenter::Uaki),
            ("EGP", BusinessCenter::Egca),
            ("NGN", BusinessCenter::Ngla),
        ];
        for (code, center) in expected {
            assert_eq!(ccy(code).settlement_center(), Some(center));
            assert_eq!(center.calendar().name(), center.code());
        }
    }

    #[test]
    fn template_currencies_resolve_to_a_center() {
        // Every currency referenced by an onboarded template (including the
        // offshore CNH) resolves to a settlement center, never `None`.
        for code in [
            "USD", "EUR", "GBP", "JPY", "CHF", "CAD", "AUD", "NZD", "TRY", "ZAR", "ILS", "INR",
            "SAR", "CNH", "CNY",
        ] {
            assert!(
                ccy(code).settlement_center().is_some(),
                "template currency {code} has no settlement center"
            );
        }
    }

    /// Every registered code has a constant, and the constant is the value
    /// the code parses to.
    #[test]
    fn every_registered_currency_is_a_constant_equal_to_its_parsed_value() {
        // A constant is usable where only a constant is.
        const PINNED: Currency = Currency::GBP;
        let registered: Vec<Currency> = Currency::registered().collect();
        assert_eq!(registered.len(), 37);
        for currency in &registered {
            assert_eq!(Currency::new(currency.code()).unwrap(), *currency);
            assert!(currency.settlement_center().is_some(), "{currency}");
        }
        assert_eq!(Currency::USD, "USD".parse().unwrap());
        assert_eq!(Currency::EUR.code(), "EUR");
        assert_eq!(
            Currency::CNH.settlement_center(),
            Some(BusinessCenter::Hkhk)
        );
        // A well-formed code outside the table is a currency with no center.
        assert_eq!(Currency::new("XXX").unwrap().settlement_center(), None);
        assert_eq!(PINNED.code(), "GBP");
    }

    #[test]
    fn a_currency_converts_from_text() {
        assert_eq!(Currency::try_from("USD").unwrap(), Currency::USD);
        assert!(Currency::try_from("usd").is_err());
    }
}
