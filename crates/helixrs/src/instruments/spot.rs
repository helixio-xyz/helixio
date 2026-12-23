//! Spot holdings: an asset owned outright and priced in another.

use std::fmt;

/// An asset held and the asset it is priced in, such as `ETH` in `USDC`.
///
/// Neither name is checked against a list, so a token, a coin or a share can
/// be described. For currencies settled on a spot date, see the FX products.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpotPair {
    base: String,
    quote: String,
}

/// Names a [`SpotPair`] refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpotPairError {
    /// The base or quote asset is blank.
    BlankName {
        /// The name left blank.
        term: &'static str,
    },
    /// The asset is priced in itself.
    SameAsset {
        /// The asset given twice.
        asset: String,
    },
}

impl fmt::Display for SpotPairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlankName { term } => write!(f, "a spot pair's {term} must not be blank"),
            Self::SameAsset { asset } => {
                write!(f, "a spot pair needs two assets, got {asset} for both")
            }
        }
    }
}

impl std::error::Error for SpotPairError {}

impl SpotPair {
    /// The asset `base`, priced in `quote`.
    ///
    /// # Errors
    ///
    /// [`SpotPairError`] for a blank name or one asset given twice.
    pub fn new(base: impl Into<String>, quote: impl Into<String>) -> Result<Self, SpotPairError> {
        let (base, quote) = (base.into(), quote.into());
        for (term, name) in [("base", &base), ("quote", &quote)] {
            if name.trim().is_empty() {
                return Err(SpotPairError::BlankName { term });
            }
        }
        if base == quote {
            return Err(SpotPairError::SameAsset { asset: base });
        }
        Ok(Self { base, quote })
    }

    /// The asset held.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The asset it is priced in.
    #[must_use]
    pub fn quote(&self) -> &str {
        &self.quote
    }
}
