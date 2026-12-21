//! Price-index (inflation) definitions and their kind table.
//!
//! A [`PriceIndex`] carries an inflation index's conventions — region, monthly
//! publication frequency, observation (availability) lag in whole months, and the
//! interpolation method used to turn a coupon date into an index observation.
//! Observed prints are market state (curve / fixings), never stored here.

use jiff::civil::Date;

use super::PriceIndex;
use crate::core::vocabulary::impl_vocabulary;
use crate::qad::Real;
use crate::statics::conventions::Frequency;

/// How a coupon date maps onto monthly index prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum IndexInterpolation {
    /// Use the single (lagged) reference month's print.
    Month,
    /// Linearly blend the lagged reference month and the next month by the
    /// coupon date's day-of-month (the "interpolated" market convention).
    Interpolated,
}

// `"interp"` is an accepted abbreviation.
impl_vocabulary! {
    IndexInterpolation, "index interpolation";
    Month        => "month";
    Interpolated => "interpolated", ["interp"];
}

impl PriceIndex {
    /// The first day of the lagged reference month for `date`: `date`'s month
    /// shifted back by `observation_lag_months`, snapped to the 1st.
    ///
    /// # Panics
    ///
    /// Only if `date` minus the lag falls outside `jiff`'s year range. The
    /// month is normalised with `rem_euclid` before use, so the day and month
    /// are always valid and only the year can leave range.
    pub fn reference_month(&self, date: Date) -> Date {
        self.reference_month_under(date, self.observation_lag_months)
    }

    /// Resolves the index level for `date` from a month-keyed `lookup` (a price
    /// print is keyed by the first of its month), applying the observation lag and
    /// interpolation method. `Month` returns the lagged month's print; `Interpolated`
    /// blends it with the next month by `date`'s day-of-month.
    ///
    /// Generic in the AD mode: the level comes back in whatever mode `lookup`
    /// supplies. A passive lookup yields a passive level; a lookup reading a
    /// lifted inflation curve yields a level carrying that curve's sensitivity.
    /// The interpolation weight is a calendar quantity and stays passive.
    pub fn observe<R: Real<Value = f64> + Copy, F>(&self, date: Date, lookup: F) -> R
    where
        F: Fn(Date) -> R,
    {
        let (m0, blend) = self.observation_months(date, self.observation_lag_months);
        match blend {
            None => lookup(m0),
            Some((m1, weight)) => {
                let l0 = lookup(m0);
                let l1 = lookup(m1);
                l0 + (l1 - l0) * weight
            }
        }
    }

    /// The **month-keyed** prints an observation at `date` under `lag_months`
    /// reads, and the weight that blends them.
    ///
    /// `(m0, None)` under [`IndexInterpolation::Month`] — one print, the lagged
    /// month's. `(m0, Some((m1, w)))` under
    /// [`IndexInterpolation::Interpolated`] — the lagged month's and the next,
    /// blended by the day of the month.
    ///
    /// **Both dates are firsts of a month, which is how a price index is
    /// published and keyed.** That is the whole reason this is exposed rather
    /// than kept inside [`observe`](Self::observe): a caller that lags a date
    /// by whole months and then looks the result up directly asks the fixing
    /// store for, say, 11 February, finds nothing because prints are keyed on
    /// the first, and silently projects a published observation off a curve.
    /// `lag_months` is the caller's rather than this index's, because a product
    /// may be written on a lag of its own.
    #[must_use]
    pub fn observation_months(&self, date: Date, lag_months: u32) -> (Date, Option<(Date, f64)>) {
        self.observation_months_under(date, lag_months, self.interpolation)
    }

    /// [`observation_months`](Self::observation_months) under a stated
    /// interpolation rather than this index's own, as a product written on its
    /// own convention reads it.
    #[must_use]
    pub fn observation_months_under(
        &self,
        date: Date,
        lag_months: u32,
        interpolation: IndexInterpolation,
    ) -> (Date, Option<(Date, f64)>) {
        let m0 = self.reference_month_under(date, lag_months);
        match interpolation {
            IndexInterpolation::Month => (m0, None),
            IndexInterpolation::Interpolated => {
                let weight = (f64::from(date.day()) - 1.0) / f64::from(days_in_month(date));
                (m0, Some((first_of_next_month(m0), weight)))
            }
        }
    }

    /// [`reference_month`](Self::reference_month) under a stated lag rather
    /// than this index's own.
    ///
    /// # Panics
    ///
    /// Only if `date` minus the lag falls outside `jiff`'s year range. The
    /// month is normalised with `rem_euclid` before use, so the day and month
    /// are always valid and only the year can leave range.
    #[must_use]
    pub fn reference_month_under(&self, date: Date, lag_months: u32) -> Date {
        date.first_of_month() - jiff::Span::new().months(lag_months)
    }
}

/// The first day of the month after `first_of_month`.
fn first_of_next_month(first_of_month: Date) -> Date {
    first_of_month + jiff::Span::new().months(1)
}

/// The number of days in `date`'s calendar month.
fn days_in_month(date: Date) -> u32 {
    u32::from(date.days_in_month().unsigned_abs())
}

/// Builds a price index. `lag_months` is the publication/observation lag in whole
/// months; publication frequency is monthly for every standard CPI.
pub(crate) fn cpi(
    name: &str,
    region: &str,
    currency: &str,
    lag_months: u32,
    interpolation: IndexInterpolation,
) -> PriceIndex {
    PriceIndex {
        name: name.to_string(),
        region: region.to_string(),
        currency: currency.to_string(),
        publication_frequency: Frequency::Monthly,
        observation_lag_months: lag_months,
        interpolation,
    }
}

index_group! {
    table = PRICE,
    kind = Price,
    ty = PriceIndex,
    {
        us_cpi_u  = "US-CPI-U" => cpi("CPURNSA", "US", "USD", 3, IndexInterpolation::Interpolated),
        uk_rpi    = "UK-RPI"   => cpi("UKRPI",   "UK", "GBP", 2, IndexInterpolation::Month),
        eur_hicpx = "EUR-HICPXT" => cpi("HICPXT", "EU", "EUR", 3, IndexInterpolation::Interpolated),
        fr_cpi    = "FR-CPI"   => cpi("FRCPI",   "FR", "EUR", 3, IndexInterpolation::Interpolated),
        // Daily interpolation with a three-month lag for Italy, Poland
        // and Turkey and a four-month lag for South Africa.
        it_foi    = "IT-FOI"   => cpi("ITCPIUNR", "IT", "EUR", 3, IndexInterpolation::Interpolated),
        pl_cpi    = "PL-CPI"   => cpi("POCPILB", "PL", "PLN", 3, IndexInterpolation::Interpolated),
        tr_cpi    = "TR-CPI"   => cpi("TUCPI",   "TR", "TRY", 3, IndexInterpolation::Interpolated),
        za_cpi    = "ZA-CPI"   => cpi("SACPI",   "ZA", "ZAR", 4, IndexInterpolation::Interpolated),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn reference_month_applies_lag() {
        let idx = uk_rpi(); // 2-month lag, Month
        // A coupon on 2026-05-15 references March 2026 (2 months back), snapped to 1st.
        assert_eq!(idx.reference_month(d(2026, 5, 15)), d(2026, 3, 1));
        // Lag that crosses a year boundary.
        let us = us_cpi_u(); // 3-month lag
        assert_eq!(us.reference_month(d(2026, 2, 10)), d(2025, 11, 1));
    }

    #[test]
    fn month_method_uses_single_print() {
        let idx = uk_rpi();
        // lookup returns the month number as the "level" so we can see which month is used.
        let lvl = idx.observe(d(2026, 5, 15), |m| f64::from(m.month()));
        assert!((lvl - 3.0).abs() < 1e-12, "March print");
    }

    #[test]
    fn interpolated_method_blends_adjacent_months() {
        let idx = us_cpi_u(); // 3-month lag, Interpolated
        // Coupon 2026-04-16: reference month Jan 2026, next Feb 2026.
        // Use a lookup that returns 100 for Jan, 112 for Feb to make the blend visible.
        let lookup = |m: Date| if m == d(2026, 1, 1) { 100.0_f64 } else { 112.0 };
        let lvl: f64 = idx.observe(d(2026, 4, 16), lookup);
        // weight = (16 - 1)/30 = 0.5; blend = 100 + 0.5*(112-100) = 106.
        assert!((lvl - 106.0).abs() < 1e-9, "blended {lvl} ~ 106");
    }

    #[test]
    fn starter_set_resolves() {
        assert_eq!(us_cpi_u().currency, "USD");
        assert_eq!(uk_rpi().observation_lag_months, 2);
        assert_eq!(eur_hicpx().interpolation, IndexInterpolation::Interpolated);
        assert_eq!(us_cpi_u().publication_frequency, Frequency::Monthly);
    }
}
