//! Linear European options on USD crypto indices.

use super::listed_option::ListedOption;
use jiff::Timestamp;

/// Invalid crypto option terms or booking instructions.
#[derive(Clone, Debug, PartialEq)]
pub struct CryptoOptionError(pub(crate) &'static str);

impl std::fmt::Display for CryptoOptionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for CryptoOptionError {}

/// A listed option with a USD reference index and separate premium denomination.
/// The listed quote is the risk universe's settlement and fee asset. One USD
/// point pays one unit of that asset per unit of underlying.
/// The caller must verify that the declared assets are cash currencies.
#[derive(Clone, Debug, PartialEq)]
pub struct CryptoOption {
    listed: ListedOption,
    trading_cutoff: Timestamp,
    index: String,
    premium_currency: String,
}

impl CryptoOption {
    /// Supply an index ending in the pair, e.g. `Composite BTC/USD`.
    /// The cutoff is inclusive. Only linear cash payoffs are supported.
    ///
    /// # Errors
    /// Refuses unsupported pairs, late cutoffs and inconsistent cash assets.
    pub fn new(
        listed: ListedOption,
        trading_cutoff: Timestamp,
        index: String,
        premium_currency: String,
        cash_asset: &str,
    ) -> Result<Self, CryptoOptionError> {
        let t = listed.terms();
        let pair = match t.underlying.as_str() {
            "BTC" => "BTC/USD",
            "ETH" => "ETH/USD",
            _ => return Err(CryptoOptionError("underlying must be BTC or ETH")),
        };
        if index.split_whitespace().next_back() != Some(pair) {
            return Err(CryptoOptionError(
                "index must end in the underlying's BTC/USD or ETH/USD pair",
            ));
        }
        if trading_cutoff > t.expiry {
            return Err(CryptoOptionError("trading cutoff must not follow expiry"));
        }
        if t.quote != cash_asset {
            return Err(CryptoOptionError(
                "settlement currency must match the declared cash asset",
            ));
        }
        for asset in [cash_asset, &premium_currency] {
            if asset.is_empty()
                || !asset
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                || matches!(asset, "BTC" | "ETH" | "XBT")
            {
                return Err(CryptoOptionError(
                    "use uppercase cash asset codes for premium and settlement, excluding BTC, XBT and ETH",
                ));
            }
        }
        Ok(Self {
            listed,
            trading_cutoff,
            index,
            premium_currency,
        })
    }

    /// The underlying listed contract, whose quote is the settlement currency.
    pub fn listed(&self) -> &ListedOption {
        &self.listed
    }
    /// Last permitted fill time.
    pub fn trading_cutoff(&self) -> Timestamp {
        self.trading_cutoff
    }
    /// USD index whose final value determines intrinsic value.
    pub fn index(&self) -> &str {
        &self.index
    }
    /// Asset in which premiums trade.
    pub fn premium_currency(&self) -> &str {
        &self.premium_currency
    }
    /// Asset in which fees and expiry cash are paid.
    pub fn settlement_currency(&self) -> &str {
        &self.listed.terms().quote
    }
}
