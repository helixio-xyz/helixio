//! Cash option marks and conditional values around a spot averaging window.
use crate::core::scalar::Scalar;
use crate::qad::{FirstOrderForward, SecondOrderForward};
use crate::{CryptoOption, IntradayFixings, ListedVolSurface, OptionKind, black76};
use jiff::{SignedDuration, Timestamp, tz::TimeZone};

/// Daily UTC expiry hour and length of the preceding spot average.
#[derive(Clone, Copy, Debug)]
pub struct SettlementWindow {
    /// UTC hour on the contract expiry date.
    pub expiry_hour: u8,
    /// Length of the window in minutes.
    pub minutes: u32,
}

impl Default for SettlementWindow {
    fn default() -> Self {
        Self {
            expiry_hour: 8,
            minutes: 30,
        }
    }
}

/// USD points per coin. Risk is sticky strike against the expiry forward.
#[derive(Clone, Debug, Default)]
pub struct WindowValue {
    /// Reference index of the contract.
    pub index: String,
    /// Observed fraction of the window.
    pub elapsed_weight: f64,
    /// Unobserved fraction of the window.
    pub remaining_weight: f64,
    /// Observed spot TWAP, absent until time has elapsed.
    pub running_average: Option<f64>,
    /// Blended index level.
    pub venue_reference: f64,
    /// Black premium on the blended level.
    pub venue_mark: f64,
    /// Conditional average option premium.
    pub fair_value: f64,
    /// Change per unit forward move.
    pub delta: f64,
    /// Delta change per unit forward move.
    pub gamma: f64,
    /// Per unit annual volatility.
    pub vega: f64,
    /// Per day, rolling new observations at the current forward.
    pub theta: f64,
    /// Published index level for the ledger, never inferred from spot.
    pub official: Option<f64>,
    /// Official minus reconstructed at expiry.
    pub difference: Option<f64>,
}

fn average(
    spot: &IntradayFixings,
    start: Timestamp,
    end: Timestamp,
    cutoff: Timestamp,
    max_age: SignedDuration,
) -> Result<f64, String> {
    // Walk backwards so each query finds the last visible change before
    // the exclusive right endpoint, even for irregular or revised samples.
    let mut right = end;
    let mut integral = 0.;
    while right > start {
        let sample = right - SignedDuration::from_nanos(1);
        let row = spot
            .at(sample, cutoff, Some(max_age), false)
            .map_err(|e| format!("spot at {sample}: {e}"))?
            .expect("missing is an error");
        if row.value <= 0. {
            return Err(format!("non-positive spot at {}", row.effective_at));
        }
        let left = row.effective_at.max(start);
        integral += row.value * right.duration_since(left).as_secs_f64();
        right = left;
    }
    Ok(integral / end.duration_since(start).as_secs_f64())
}

fn official_level(
    history: &IntradayFixings,
    expiry: Timestamp,
    cutoff: Timestamp,
) -> Result<f64, String> {
    let row = history
        .at(expiry, cutoff, Some(SignedDuration::ZERO), false)
        .map_err(|e| format!("official at {expiry}: {e}"))?
        .ok_or("missing official settlement")?;
    if row.value <= 0. {
        return Err("non-positive official settlement".into());
    }
    Ok(row.value)
}

// First-order lognormal approximation. A shock persists over the fraction
// of the remaining window after it. Integrating squared exposure gives L/3.
fn conditional<R: Scalar>(
    forward: R,
    vol: R,
    left: R,
    window: f64,
    residual: R,
    kind: OptionKind,
) -> R {
    let (weighted, variance_time) = if left.value() <= window {
        (forward * (left / window), left / 3.)
    } else {
        (forward, left - 2. * window / 3.)
    };
    if residual.value() <= 0. {
        return match kind {
            OptionKind::Call => weighted - residual,
            OptionKind::Put => R::additive_identity(),
        };
    }
    // Scale to unit strike so the strike left after fixing can move with time.
    residual
        * black76(
            weighted / residual,
            1.,
            vol * variance_time.sqrt(),
            1.,
            kind,
        )
        .expect("positive forward and residual")
}

impl SettlementWindow {
    /// Value one underlying unit. Supply a surface before expiry. An optional
    /// official history requests an exact expiry observation once expired.
    ///
    /// # Errors
    /// Reject mismatched expiry, invalid inputs and incomplete fixing histories.
    pub fn value(
        &self,
        option: &CryptoOption,
        at: Timestamp,
        spot: &IntradayFixings,
        max_age: SignedDuration,
        surface: Option<&ListedVolSurface>,
        official: Option<&IntradayFixings>,
    ) -> Result<WindowValue, String> {
        let listed = option.listed();
        let terms = listed.terms();
        let expiry = terms.expiry;
        let clock = expiry.to_zoned(TimeZone::UTC).time();
        if self.minutes == 0
            || max_age.is_negative()
            || clock.hour().cast_unsigned() != self.expiry_hour
            || clock.minute() != 0
            || clock.second() != 0
            || clock.subsec_nanosecond() != 0
        {
            return Err("invalid settlement window, UTC expiry or max_age".into());
        }
        let duration = SignedDuration::from_mins(i64::from(self.minutes));
        let start = expiry.checked_sub(duration).map_err(|e| e.to_string())?;
        let end = at.clamp(start, expiry);
        let elapsed_weight = end.duration_since(start).as_secs_f64() / duration.as_secs_f64();
        let remaining_weight = expiry.duration_since(end).as_secs_f64() / duration.as_secs_f64();
        let running_average = (end > start)
            .then(|| average(spot, start, end, at, max_age))
            .transpose()?;
        let known = elapsed_weight * running_average.unwrap_or_default();
        let mut out = WindowValue {
            index: option.index().into(),
            elapsed_weight,
            remaining_weight,
            running_average,
            ..WindowValue::default()
        };
        if at >= expiry {
            out.venue_reference = known;
            out.venue_mark = (terms.kind.sign() * (known - terms.strike)).max(0.);
            out.fair_value = out.venue_mark;
            if let Some(history) = official {
                let level = official_level(history, expiry, at)?;
                out.official = Some(level);
                out.difference = Some(level - known);
            }
            return Ok(out);
        }
        let surface = surface.ok_or("surface required before expiry")?;
        let market = surface
            .option_market(listed, at)
            .map_err(|e| e.to_string())?;
        out.venue_reference = known + remaining_weight * market.forward;
        out.venue_mark = listed
            .model_price(
                &crate::OptionMarket {
                    forward: out.venue_reference,
                    ..market
                },
                at,
            )
            .map_err(|e| e.to_string())?;
        let left = listed.expiry_years(at);
        let window = listed.expiry_years(start);
        // Preserve the small residual when the running average equals the strike.
        let residual = match running_average {
            Some(avg) if remaining_weight < 0.5 => (terms.strike - avg) + remaining_weight * avg,
            _ => terms.strike - known,
        };
        let c = SecondOrderForward::constant;
        let moved = conditional(
            SecondOrderForward::variable(market.forward),
            c(market.vol),
            c(left),
            window,
            c(residual),
            terms.kind,
        );
        out.fair_value = market.discount * moved.value();
        out.delta = market.discount * moved.first_derivative();
        out.gamma = market.discount * moved.second_derivative();
        let fixed = FirstOrderForward::constant;
        let variable = FirstOrderForward::variable;
        let by_vol = conditional(
            fixed(market.forward),
            variable(market.vol),
            fixed(left),
            window,
            fixed(residual),
            terms.kind,
        );
        out.vega = market.discount * by_vol.first_derivative();
        let strike = if at >= start {
            fixed(residual) + (variable(left) - left) * (market.forward / window)
        } else {
            fixed(residual)
        };
        let by_time = conditional(
            fixed(market.forward),
            fixed(market.vol),
            variable(left),
            window,
            strike,
            terms.kind,
        );
        let rate = surface.zero_rate(expiry).map_err(|e| e.to_string())?;
        out.theta = (rate * out.fair_value - market.discount * by_time.first_derivative()) / 365.;
        Ok(out)
    }
}
