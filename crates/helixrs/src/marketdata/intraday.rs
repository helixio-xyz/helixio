//! Intraday observations on a continuous UTC timeline, independent of date fixings.

use jiff::{SignedDuration, Timestamp};
use std::fmt;

/// One version of a fixing. The series name identifies the instrument and
/// measure (for example, BTC-USD index). Source identifies its publisher.
#[derive(Clone, Debug, PartialEq)]
pub struct IntradayFixing {
    /// Instrument and measure.
    pub series: String,
    /// Publisher of this series.
    pub source: String,
    /// Instant the value describes.
    pub effective_at: Timestamp,
    /// First instant this version is public.
    pub published_at: Timestamp,
    /// Higher versions supersede lower ones for the same effective time.
    pub revision: u64,
    /// Finite observation in the series' units.
    pub value: f64,
    /// Optional confidence reported by the source, in its own units.
    pub confidence: Option<f64>,
}

/// Why an intraday observation cannot be supplied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntradayFixingError {
    /// Invalid history or policy.
    Invalid(&'static str),
    /// No observation satisfies both time limits.
    Missing,
    /// The latest visible observation is too old.
    Stale {
        /// Elapsed time since the observation.
        age: SignedDuration,
        /// Longest permitted age.
        max_age: SignedDuration,
    },
}

impl fmt::Display for IntradayFixingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) => f.write_str(why),
            Self::Missing => f.write_str("missing intraday fixing at the requested cutoff"),
            Self::Stale { age, max_age } => {
                write!(f, "stale intraday fixing aged {age}, maximum {max_age}")
            }
        }
    }
}

impl std::error::Error for IntradayFixingError {}

/// Immutable history of one series from one source, including corrections.
/// At a shared UTC instant, apply visible fixings first, fills in sequence
/// order next, then option settlement. Funding still uses the pre-fill size.
#[derive(Clone, Debug)]
pub struct IntradayFixings(Vec<IntradayFixing>);

impl fmt::Display for IntradayFixings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.first() {
            Some(row) => write!(
                f,
                "IntradayFixings({:?}, source={:?}, observations={})",
                row.series,
                row.source,
                self.0.len()
            ),
            None => f.write_str("IntradayFixings(observations=0)"),
        }
    }
}

impl IntradayFixings {
    /// Accept irregular samples in any order, including an empty history.
    ///
    /// # Errors
    /// Reject mixed or blank identifiers, non-finite data and duplicate versions.
    pub fn new(mut observations: Vec<IntradayFixing>) -> Result<Self, IntradayFixingError> {
        use IntradayFixingError::Invalid;
        for row in &observations {
            if row.series.trim().is_empty() || row.source.trim().is_empty() {
                return Err(Invalid("series and source must be non-empty"));
            }
            if row.series != observations[0].series || row.source != observations[0].source {
                return Err(Invalid("use one series and source per history"));
            }
            if !row.value.is_finite() || row.confidence.is_some_and(|x| !x.is_finite()) {
                return Err(Invalid("value and confidence must be finite"));
            }
        }
        let key = |row: &IntradayFixing| (row.effective_at, row.revision);
        observations.sort_unstable_by_key(key);
        if observations
            .windows(2)
            .any(|pair| key(&pair[0]) == key(&pair[1]))
        {
            return Err(Invalid("duplicate revision for the same effective time"));
        }
        Ok(Self(observations))
    }

    /// Last observation effective by the sample time and published by the
    /// valuation cutoff. Both bounds are inclusive. Require sample at or before the
    /// cutoff to prevent look-ahead. Choose the highest visible revision at
    /// that effective time, even if publications arrived out of order.
    ///
    /// Age runs from effective time to sample time, including weekends.
    /// No age limit carries forward indefinitely. Zero requires an exact sample.
    ///
    /// # Errors
    /// Negative age limits and future samples are invalid. Missing and stale
    /// observations are errors unless an explicit gap is requested.
    pub fn at(
        &self,
        sample: Timestamp,
        cutoff: Timestamp,
        max_age: Option<SignedDuration>,
        allow_missing: bool,
    ) -> Result<Option<&IntradayFixing>, IntradayFixingError> {
        use IntradayFixingError::{Invalid, Missing, Stale};
        if sample > cutoff {
            return Err(Invalid("sample must be at or before cutoff"));
        }
        if max_age.is_some_and(|age| age.is_negative()) {
            return Err(Invalid("max_age must be non-negative"));
        }
        let end = self.0.partition_point(|row| row.effective_at <= sample);
        let Some(row) = self.0[..end]
            .iter()
            .rev()
            .find(|row| row.published_at <= cutoff)
        else {
            return if allow_missing {
                Ok(None)
            } else {
                Err(Missing)
            };
        };
        let age = sample.duration_since(row.effective_at);
        if let Some(max_age) = max_age
            && age > max_age
        {
            return if allow_missing {
                Ok(None)
            } else {
                Err(Stale { age, max_age })
            };
        }
        Ok(Some(row))
    }
}
