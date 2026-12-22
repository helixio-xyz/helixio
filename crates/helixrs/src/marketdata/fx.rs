//! FX spot rates.
//!
//! A spot rate is a market observation with its own risk axis — the FX delta —
//! so it follows the same storage/lift/substitution rule as a curve pillar or a
//! fixing.
//!
//! Rates are stored **one way per pair** and the inverse is derived, because a
//! store holding both `EURUSD` and `USDEUR` as independent numbers can hold two
//! that disagree, and it would report FX delta on two axes for one market fact.
//! Deriving the inverse also means the reciprocal's sensitivity falls out of the
//! mode's own arithmetic rather than being asserted.

use std::borrow::Cow;

use jiff::civil::Date;

use super::MarketDataError;
use crate::core::scalar::Scalar;
use crate::statics::money::Currency;

/// An ordered currency pair, quoted as *quote units per one base*.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurrencyPair {
    /// The base currency — the one unit being priced.
    pub base: Currency,
    /// The quote currency — what it is priced in.
    pub quote: Currency,
}

impl CurrencyPair {
    /// The pair `base/quote`.
    #[must_use]
    pub fn new(base: Currency, quote: Currency) -> Self {
        Self { base, quote }
    }

    /// This pair the other way round.
    #[must_use]
    pub fn inverse(self) -> Self {
        Self {
            base: self.quote,
            quote: self.base,
        }
    }
}

/// A spelling that names no currency pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrencyPairParseError(pub String);

impl std::fmt::Display for CurrencyPairParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is not a currency pair; write BASE/QUOTE, as EUR/USD",
            self.0
        )
    }
}

impl std::error::Error for CurrencyPairParseError {}

/// The inverse of [`Display`](std::fmt::Display): `BASE/QUOTE`, and the
/// market's unslashed `BASEQUOTE` spelling too. Two distinct currencies.
impl std::str::FromStr for CurrencyPair {
    type Err = CurrencyPairParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let fail = || CurrencyPairParseError(trimmed.to_owned());
        let (base, quote) = match trimmed.split_once('/') {
            Some((b, q)) => (b.trim(), q.trim()),
            None if trimmed.len() == 6 && trimmed.is_ascii() => trimmed.split_at(3),
            None => return Err(fail()),
        };
        let base: Currency = base.parse().map_err(|_| fail())?;
        let quote: Currency = quote.parse().map_err(|_| fail())?;
        if base == quote {
            return Err(fail());
        }
        Ok(Self::new(base, quote))
    }
}

/// Ordered by the two codes, so a store's pairs sort predictably and a lookup
/// can binary-search them. `Currency` itself carries no order — it is a
/// validated three-byte code, and nothing below this layer needs to sort one.
impl Ord for CurrencyPair {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.base.code(), self.quote.code()).cmp(&(other.base.code(), other.quote.code()))
    }
}

impl PartialOrd for CurrencyPair {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for CurrencyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.base, self.quote)
    }
}

/// FX spot rates, one stored direction per pair.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxRates {
    /// Sorted, index-aligned with `rates`.
    pairs: Vec<CurrencyPair>,
    /// The free parameters: quote units per one base, in pair order.
    rates: Vec<f64>,
    /// The date each pair's quote settles on, in pair order; `None` for a
    /// quote that settles today. A market dates its pairs when it pins them.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    settlements: Vec<Option<Date>>,
    /// The date the pairs were dated off, kept so a cross derived through a
    /// bridge can be dated by the same rule; `None` for an undated store.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference: Option<Date>,
}

impl FxRates {
    /// The currencies a chain of quoted pairs visits from `pair.base` to
    /// `pair.quote`, both ends included; `None` when no chain links them.
    ///
    /// **Deterministic by construction**: the search is breadth-first, so the
    /// chain is a shortest one, and each currency's neighbours are visited in
    /// ascending currency-code order, so among chains of equal length the
    /// first by code wins — for one intermediate, the first bridging currency
    /// in code order. Two stores holding the same rates choose the same
    /// route. That matters beyond tidiness — the route decides which legs a
    /// conversion reads, and therefore which rows its risk lands on. An
    /// insertion-order-dependent choice would give one market two ladders.
    fn route_for(&self, pair: CurrencyPair) -> Option<Vec<Currency>> {
        let mut currencies: Vec<Currency> =
            self.pairs.iter().flat_map(|p| [p.base, p.quote]).collect();
        currencies.sort_unstable_by(|a, b| a.code().cmp(b.code()));
        currencies.dedup_by(|a, b| a.code() == b.code());
        // `came_from[i]` is the index the search first reached currency `i`
        // from; the start is its own parent.
        let index = |c: Currency| currencies.iter().position(|x| *x == c);
        let (start, goal) = (index(pair.base)?, index(pair.quote)?);
        let mut came_from: Vec<Option<usize>> = vec![None; currencies.len()];
        came_from[start] = Some(start);
        let mut frontier = std::collections::VecDeque::from([start]);
        while let Some(at) = frontier.pop_front() {
            if at == goal {
                let mut route = vec![currencies[goal]];
                let mut i = goal;
                while i != start {
                    i = came_from[i]?;
                    route.push(currencies[i]);
                }
                route.reverse();
                return Some(route);
            }
            for (next, c) in currencies.iter().enumerate() {
                if came_from[next].is_none() && self.holds(CurrencyPair::new(currencies[at], *c)) {
                    came_from[next] = Some(at);
                    frontier.push_back(next);
                }
            }
        }
        None
    }

    /// Whether this pair is quoted, in either direction.
    fn holds(&self, pair: CurrencyPair) -> bool {
        self.position(pair).is_some() || self.position(pair.inverse()).is_some()
    }

    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a store from `(pair, rate)` quotes.
    ///
    /// # Errors
    /// [`MarketDataError::Malformed`] if a rate is not finite and strictly
    /// positive, if the
    /// same pair is quoted twice with different rates, or if both directions of
    /// one pair are supplied — the inverse is derived, and supplying it
    /// separately invites the two to disagree.
    pub fn from_quotes(quotes: &[(CurrencyPair, f64)]) -> Result<Self, MarketDataError> {
        let mut ordered: std::collections::BTreeMap<CurrencyPair, f64> =
            std::collections::BTreeMap::new();
        for (pair, rate) in quotes {
            // Written so NaN fails it too: `NaN <= 0.0` is false.
            if !(rate.is_finite() && *rate > 0.0) {
                return Err(MarketDataError::Malformed(
                    "an FX rate must be finite and strictly positive",
                ));
            }
            if pair.base == pair.quote {
                return Err(MarketDataError::Malformed(
                    "a currency has no exchange rate against itself",
                ));
            }
            if ordered.contains_key(&pair.inverse()) {
                return Err(MarketDataError::Malformed(
                    "both directions of one pair were supplied; the inverse is derived",
                ));
            }
            if let Some(existing) = ordered.get(pair)
                && (existing - rate).abs() > f64::EPSILON
            {
                return Err(MarketDataError::Malformed(
                    "the same pair was quoted at two different rates",
                ));
            }
            ordered.insert(*pair, *rate);
        }
        let mut pairs = Vec::with_capacity(ordered.len());
        let mut rates = Vec::with_capacity(ordered.len());
        for (pair, rate) in ordered {
            pairs.push(pair);
            rates.push(rate);
        }
        let settlements = vec![None; pairs.len()];
        Ok(Self {
            pairs,
            rates,
            settlements,
            reference: None,
        })
    }

    /// The spot date `pair` settles on off `reference`: the registered FX
    /// index's value date where one resolves for the pair, else the market's
    /// two-day rule on both currencies' centres; `None` where neither rule
    /// can date it.
    fn spot_date(pair: CurrencyPair, reference: Date) -> Option<Date> {
        use crate::statics::indices::{AnyIndex, FxIndex, registry};
        if let Some(AnyIndex::Fx(index)) =
            registry::lookup(&FxIndex::canonical_name(&pair.base, &pair.quote))
        {
            return Some(index.value_date(reference));
        }
        FxIndex::market_default(pair.base, pair.quote).map(|index| index.value_date(reference))
    }

    /// This store with every pair dated by `settle`: the spot date its quote
    /// settles on, `None` for a quote that settles today.
    #[must_use]
    pub fn with_settlements(mut self, settle: impl Fn(CurrencyPair) -> Option<Date>) -> Self {
        self.settlements = self.pairs.iter().map(|p| settle(*p)).collect();
        self
    }

    /// This store with every undated pair dated at its spot date off
    /// `reference`: the registered FX index's value date where one resolves
    /// for the pair, else the market's two-day rule on both currencies'
    /// centres. A pair already dated keeps its date, so a market's store and
    /// a calibration's agree on when each quote settles; a pair neither rule
    /// can date settles today.
    #[must_use]
    pub fn dated(mut self, reference: Date) -> Self {
        let already: Vec<Option<Date>> = self.settlements.clone();
        let pairs = self.pairs.clone();
        self.reference = Some(reference);
        self.with_settlements(|pair| {
            let at = pairs.iter().position(|p| *p == pair)?;
            already[at].or_else(|| Self::spot_date(pair, reference))
        })
    }

    /// The same quotes read on a later day, `reference`: a pair settling at
    /// its spot date settles at the one off `reference`, and a pair dated any
    /// other way keeps its date.
    #[must_use]
    pub(crate) fn redated(mut self, reference: Date) -> Self {
        if let Some(was) = self.reference {
            for (pair, settles) in self.pairs.iter().zip(&mut self.settlements) {
                if *settles == Self::spot_date(*pair, was) {
                    *settles = None;
                }
            }
        }
        self.dated(reference)
    }

    /// The date `pair`'s quote settles on, either way round. A pair quoted
    /// only through a bridge is a cross, and settles on its own spot date
    /// by the rule the store was dated under. `None` for a pair the store
    /// cannot reach, or one settling today.
    #[must_use]
    pub fn settlement(&self, pair: CurrencyPair) -> Option<Date> {
        if let Some(i) = self
            .position(pair)
            .or_else(|| self.position(pair.inverse()))
        {
            return self.settlements[i];
        }
        let reference = self.reference?;
        self.route_for(pair)?;
        Self::spot_date(pair, reference)
    }

    /// The free parameters — one rate per stored pair.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.rates
    }

    /// The pair each parameter belongs to, in parameter order.
    #[must_use]
    pub fn parameter_keys(&self) -> &[CurrencyPair] {
        &self.pairs
    }

    /// How many pairs the store holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rates.len()
    }

    /// Whether the store holds no rates.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rates.is_empty()
    }

    fn position(&self, pair: CurrencyPair) -> Option<usize> {
        self.pairs.binary_search(&pair).ok()
    }

    /// This store lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FxView<'_, R> {
        FxView {
            data: self,
            params: R::lift(&self.rates),
        }
    }

    /// This store lifted into mode `R` over `params`.
    ///
    /// # Errors
    /// [`MarketDataError::ParameterCountMismatch`] if `params` is the wrong
    /// length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<FxView<'a, R>, MarketDataError> {
        if params.len() != self.rates.len() {
            return Err(MarketDataError::ParameterCountMismatch {
                expected: self.rates.len(),
                given: params.len(),
            });
        }
        Ok(FxView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }
}

/// [`FxRates`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct FxView<'a, R: Scalar> {
    data: &'a FxRates,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> FxView<'a, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The spot rate for `pair`: quote units per one base.
    ///
    /// A pair stored the other way round is answered by its reciprocal, which
    /// carries the reciprocal's sensitivity because the mode's own arithmetic
    /// computes it. A pair quoted in neither direction is chained through the
    /// quotes that bridge it. A currency against itself is one.
    ///
    /// # Errors
    /// [`MarketDataError::MissingFxRate`] naming the pair, if neither direction
    /// was supplied and no chain of quotes bridges it.
    pub fn rate(&self, pair: CurrencyPair) -> Result<R, MarketDataError> {
        if pair.base == pair.quote {
            return Ok(R::multiplicative_identity());
        }
        if let Some(quoted) = self.quoted(pair) {
            return Ok(quoted);
        }
        // Neither direction is quoted, so chain it. The product is formed in
        // the mode, which is the whole reason this belongs here rather than in
        // a helper that reproduces the arithmetic: each multiplication is
        // recorded, so the derived rate's sensitivity reaches **every** leg
        // on the route without anything computing a derivative — exactly as
        // the reciprocal's already arrives from `one / x` in `quoted` below.
        //
        // A conversion across a chained pair therefore contributes a risk row
        // to each leg it read, and none to the pair it converted, which is
        // what a hedger actually holds.
        if let Some(route) = self.data.route_for(pair) {
            let mut hops = route
                .windows(2)
                .map(|w| self.quoted(CurrencyPair::new(w[0], w[1])));
            let first = hops.next().flatten().ok_or_else(|| Self::missing(pair))?;
            return hops.try_fold(first, |acc, hop| {
                hop.map(|h| acc * h).ok_or_else(|| Self::missing(pair))
            });
        }
        Err(Self::missing(pair))
    }

    /// This pair as quoted, directly or by its reciprocal. `None` when neither
    /// direction is stored — no bridging.
    fn quoted(&self, pair: CurrencyPair) -> Option<R> {
        if let Some(i) = self.data.position(pair) {
            return Some(self.params.as_ref()[i]);
        }
        self.data
            .position(pair.inverse())
            .map(|i| R::multiplicative_identity() / self.params.as_ref()[i])
    }

    fn missing(pair: CurrencyPair) -> MarketDataError {
        MarketDataError::MissingFxRate {
            pair: pair.to_string().into_boxed_str(),
        }
    }

    /// `amount` in `from`, converted to `to`.
    ///
    /// # Errors
    /// As [`rate`](Self::rate).
    pub fn convert(&self, amount: R, from: Currency, to: Currency) -> Result<R, MarketDataError> {
        Ok(amount * self.rate(CurrencyPair::new(from, to))?)
    }

    /// The date `pair`'s quote settles on — see [`FxRates::settlement`].
    #[must_use]
    pub fn settlement(&self, pair: CurrencyPair) -> Option<Date> {
        self.data.settlement(pair)
    }

    /// The rate `pair` converts at **today**: the quote carried from its
    /// settlement date back to the valuation date through the two
    /// currencies' discount factors, `rate · D_quote(settle) / D_base(settle)`
    /// — the quote itself where the pair settles today.
    ///
    /// `discount_to` answers a currency's discount factor to a date in the
    /// mode, so the factors' own sensitivity reaches the result; it decides
    /// which curve a currency discounts on. A pair reached through a bridge
    /// is the cross quote — the product of the hop quotes, as [`rate`] forms
    /// it — carried from the cross's own spot date, so only the two end
    /// currencies are ever discounted.
    ///
    /// [`rate`]: Self::rate
    ///
    /// # Errors
    /// [`MarketDataError::MissingFxRate`] where no route quotes the pair;
    /// whatever `discount_to` refuses.
    pub fn today_rate<E: From<MarketDataError>>(
        &self,
        pair: CurrencyPair,
        mut discount_to: impl FnMut(Currency, Date) -> Result<R, E>,
    ) -> Result<R, E> {
        if pair.base == pair.quote {
            return Ok(R::multiplicative_identity());
        }
        let quoted = self.rate(pair)?;
        self.carried(pair, quoted, &mut discount_to)
    }

    /// `quoted` carried from `pair`'s settlement to today.
    fn carried<E>(
        &self,
        pair: CurrencyPair,
        quoted: R,
        discount_to: &mut impl FnMut(Currency, Date) -> Result<R, E>,
    ) -> Result<R, E> {
        match self.data.settlement(pair) {
            None => Ok(quoted),
            Some(settle) => {
                let quote_factor = discount_to(pair.quote, settle)?;
                let base_factor = discount_to(pair.base, settle)?;
                Ok(quoted * quote_factor / base_factor)
            }
        }
    }

    /// This view re-lifted at the passive mode, borrowing the same storage.
    #[must_use]
    pub fn passive(&self) -> FxView<'a, f64> {
        self.data.view::<f64>()
    }
}

#[cfg(test)]
mod tests {
    use super::{CurrencyPair, FxRates};
    use crate::marketdata::MarketDataError;
    use crate::qad::{Adjoint, FirstOrderForward, Tape};
    use crate::statics::money::Currency;
    use std::borrow::Cow;

    fn ccy(s: &str) -> Currency {
        s.parse().expect("a currency")
    }
    fn pair(a: &str, b: &str) -> CurrencyPair {
        CurrencyPair::new(ccy(a), ccy(b))
    }
    fn rates() -> FxRates {
        FxRates::from_quotes(&[(pair("EUR", "USD"), 1.0850), (pair("GBP", "USD"), 1.2700)])
            .expect("well formed")
    }

    /// NaN slips past a `<= 0.0` test, so a feed's NaN tick would price the
    /// whole book as NaN; it is refused with the infinities.
    #[test]
    fn a_rate_that_is_not_a_finite_positive_number_is_refused() {
        for rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.1] {
            assert!(
                matches!(
                    FxRates::from_quotes(&[(pair("EUR", "USD"), rate)]),
                    Err(MarketDataError::Malformed(_))
                ),
                "{rate}"
            );
        }
    }

    #[test]
    fn the_inverse_is_derived_not_stored() {
        let r = rates();
        let v = r.view::<f64>();
        let got = v.rate(pair("USD", "EUR")).expect("derived");
        assert!((got - 1.0 / 1.0850).abs() < 1e-15, "{got}");
        // One market fact, one parameter.
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn a_missing_pair_names_itself() {
        let v = rates();
        let v = v.view::<f64>();
        assert_eq!(
            v.rate(pair("JPY", "CHF")).err(),
            Some(MarketDataError::MissingFxRate {
                pair: "JPY/CHF".into()
            })
        );
    }

    #[test]
    fn supplying_both_directions_is_refused() {
        let err =
            FxRates::from_quotes(&[(pair("EUR", "USD"), 1.0850), (pair("USD", "EUR"), 0.9217)])
                .expect_err("contradictory");
        assert!(matches!(err, MarketDataError::Malformed(_)));
    }

    #[test]
    fn a_pair_of_one_currency_is_refused() {
        assert!(FxRates::from_quotes(&[(pair("EUR", "EUR"), 1.0)]).is_err());
    }

    #[test]
    fn the_passive_lift_borrows_its_parameters() {
        let r = rates();
        let v = r.view::<f64>();
        assert!(matches!(v.params, Cow::Borrowed(_)));
        assert!(std::ptr::eq(
            v.parameters().as_ptr(),
            r.parameters().as_ptr()
        ));
    }

    /// The derived inverse carries the reciprocal's own sensitivity — which is
    /// the point of deriving it rather than storing a second number.
    #[test]
    fn the_derived_inverse_carries_the_reciprocal_sensitivity() {
        let r = rates();
        let i = r
            .parameter_keys()
            .iter()
            .position(|p| *p == pair("EUR", "USD"))
            .expect("stored");

        let mut params: Vec<FirstOrderForward<f64>> = r
            .parameters()
            .iter()
            .copied()
            .map(FirstOrderForward::<f64>::from)
            .collect();
        params[i] = FirstOrderForward::with_derivative(r.parameters()[i], 1.0);
        let v = r.view_with(&params).expect("the store's own count");

        let direct = v.rate(pair("EUR", "USD")).expect("quoted");
        assert_eq!(direct.first_derivative(), 1.0);

        let inverse = v.rate(pair("USD", "EUR")).expect("derived");
        let spot = r.parameters()[i];
        assert!(
            (inverse.first_derivative() + 1.0 / (spot * spot)).abs() < 1e-12,
            "d(1/x)/dx should be -1/x^2, got {}",
            inverse.first_derivative()
        );
    }

    #[test]
    fn conversion_uses_the_pair_it_names() {
        let r = rates();
        let v = r.view::<f64>();
        let got = v.convert(100.0, ccy("EUR"), ccy("USD")).expect("quoted");
        assert!((got - 108.50).abs() < 1e-12, "{got}");
    }

    #[test]
    fn values_agree_across_modes() {
        let r = rates();
        let p = pair("USD", "EUR");
        let passive = r.view::<f64>().rate(p).expect("derived");
        let mut tape = Tape::<f64>::empty();
        let active = {
            let _rec = tape.record();
            r.view::<Adjoint<f64>>().rate(p).expect("derived").value()
        };
        assert_eq!(passive, active);
        assert_eq!(
            passive,
            r.view::<FirstOrderForward<f64>>()
                .rate(p)
                .expect("derived")
                .value()
        );
    }

    /// A hub market answers its crosses, and the reverse cross is the
    /// reciprocal of the same product.
    #[test]
    fn a_hub_market_answers_its_crosses() {
        // The fixture is a hub market: both majors on USD.
        let r = rates();
        let v = r.view::<f64>();
        let want = 1.0850 / 1.2700; // EUR->USD->GBP
        let got = v.rate(pair("EUR", "GBP")).expect("bridged");
        assert!((got - want).abs() < 1e-15, "{got} vs {want}");
        let back = v.rate(pair("GBP", "EUR")).expect("bridged");
        assert!((back - 1.0 / want).abs() < 1e-15, "{back}");
        // And the identity and quoted paths answer without bridging.
        assert_eq!(v.rate(pair("EUR", "USD")).expect("quoted"), 1.0850);
        assert_eq!(v.rate(pair("USD", "EUR")).expect("inverse"), 1.0 / 1.0850);
        assert_eq!(v.rate(pair("EUR", "EUR")).expect("identity"), 1.0);
    }

    /// A quoted cross wins over the derivable one — a cross is its own market
    /// and may differ from the product of its legs by a real basis.
    #[test]
    fn a_quoted_cross_overrides_the_derivation() {
        let derived = 1.0850 / 1.2700;
        let quoted = derived * 1.001; // a basis a desk actually observes
        let r = FxRates::from_quotes(&[
            (pair("EUR", "USD"), 1.0850),
            (pair("GBP", "USD"), 1.2700),
            (pair("EUR", "GBP"), quoted),
        ])
        .expect("a cross is not a duplicated inverse");
        let v = r.view::<f64>();
        let got = v.rate(pair("EUR", "GBP")).expect("quoted");
        assert_eq!(got, quoted, "the quoted cross must win");
        assert!(
            (got - derived).abs() > 1e-9,
            "the fixture must actually differ"
        );
    }

    /// A pair with no bridge still names itself.
    #[test]
    fn an_unbridgeable_pair_still_names_itself() {
        let r = FxRates::from_quotes(&[(pair("EUR", "USD"), 1.0850)]).expect("well formed");
        let v = r.view::<f64>();
        let err = v.rate(pair("EUR", "JPY")).expect_err("no bridge");
        let MarketDataError::MissingFxRate { pair: named } = &err else {
            panic!("expected MissingFxRate, got {err}");
        };
        assert!(named.contains("EUR") && named.contains("JPY"), "{named}");
    }

    /// The bridge does not depend on the order quotes were supplied in.
    ///
    /// Two currencies can carry EUR to JPY here. Whichever the rule picks, it
    /// must pick the same one both times — the choice decides which legs a
    /// conversion reads, and therefore which rows its risk lands on.
    #[test]
    fn the_pivot_does_not_depend_on_insertion_order() {
        let quotes = [
            (pair("EUR", "USD"), 1.0850),
            (pair("USD", "JPY"), 157.0),
            (pair("EUR", "GBP"), 0.8543),
            (pair("GBP", "JPY"), 199.4),
        ];
        let mut reversed = quotes;
        reversed.reverse();
        let a = FxRates::from_quotes(&quotes).expect("well formed");
        let b = FxRates::from_quotes(&reversed).expect("well formed");
        let (a, b) = (a.view::<f64>(), b.view::<f64>());
        let ra = a.rate(pair("EUR", "JPY")).expect("bridged");
        let rb = b.rate(pair("EUR", "JPY")).expect("bridged");
        assert_eq!(ra, rb, "the bridge moved with insertion order");
        // The documented rule: the first bridging currency in ascending code
        // order. GBP sorts before USD, so the GBP legs are the ones read.
        let via_gbp = 0.8543 * 199.4;
        assert!((ra - via_gbp).abs() < 1e-12, "{ra} is not the GBP route");
    }

    /// The point of deriving rather than demanding a quote: a bridged rate's
    /// sensitivity reaches **both legs**, because the product is formed in the
    /// mode rather than by a formula that reproduces it.
    ///
    /// A desk converting across EUR/JPY on a USD-hub market holds EUR/USD and
    /// USD/JPY, and that is what the derivative says — analytically, since
    /// `d(a·b)/da = b` and `d(a·b)/db = a`.
    #[test]
    fn a_bridged_rate_carries_sensitivity_to_both_legs() {
        let r = FxRates::from_quotes(&[(pair("EUR", "USD"), 1.0850), (pair("USD", "JPY"), 157.0)])
            .expect("well formed");
        let seeded = |p: CurrencyPair| -> f64 {
            let i = r
                .parameter_keys()
                .iter()
                .position(|k| *k == p)
                .expect("stored");
            let mut params: Vec<FirstOrderForward<f64>> = r
                .parameters()
                .iter()
                .copied()
                .map(FirstOrderForward::<f64>::from)
                .collect();
            params[i] = FirstOrderForward::with_derivative(r.parameters()[i], 1.0);
            let v = r.view_with(&params).expect("the store's own count");
            v.rate(pair("EUR", "JPY"))
                .expect("bridged")
                .first_derivative()
        };
        // Each leg moves the cross by the *other* leg's rate.
        assert!(
            (seeded(pair("EUR", "USD")) - 157.0).abs() < 1e-9,
            "EUR/USD leg: {}",
            seeded(pair("EUR", "USD"))
        );
        assert!(
            (seeded(pair("USD", "JPY")) - 1.0850).abs() < 1e-9,
            "USD/JPY leg: {}",
            seeded(pair("USD", "JPY"))
        );
    }

    /// A pair three hops apart is chained: SEK/JPY through EUR and USD is
    /// 15.209375, and each of the three legs moves it by the
    /// derivative of the product.
    #[test]
    fn a_pair_several_hops_apart_is_chained() {
        let r = FxRates::from_quotes(&[
            (pair("EUR", "SEK"), 11.20),
            (pair("EUR", "USD"), 1.0850),
            (pair("USD", "JPY"), 157.0),
        ])
        .expect("well formed");
        let passive = r.view::<f64>();
        let got = passive.rate(pair("SEK", "JPY")).expect("chained");
        assert!((got - 15.209_375).abs() < 1e-12, "{got}");
        let back = passive.rate(pair("JPY", "SEK")).expect("chained");
        assert!((back * got - 1.0).abs() < 1e-15, "{back}");
        let seeded = |p: CurrencyPair| -> f64 {
            let i = r
                .parameter_keys()
                .iter()
                .position(|k| *k == p)
                .expect("stored");
            let mut params: Vec<FirstOrderForward<f64>> = r
                .parameters()
                .iter()
                .copied()
                .map(FirstOrderForward::<f64>::from)
                .collect();
            params[i] = FirstOrderForward::with_derivative(r.parameters()[i], 1.0);
            let v = r.view_with(&params).expect("the store's own count");
            v.rate(pair("SEK", "JPY"))
                .expect("chained")
                .first_derivative()
        };
        // d(u·v/s)/ds = -rate/s, d/du = rate/u, d/dv = rate/v.
        let checks = [
            (pair("EUR", "SEK"), -got / 11.20),
            (pair("EUR", "USD"), got / 1.0850),
            (pair("USD", "JPY"), got / 157.0),
        ];
        for (leg, want) in checks {
            let d = seeded(leg);
            assert!((d - want).abs() < 1e-9 * want.abs(), "{leg}: {d} vs {want}");
        }
    }

    /// Two routes of equal length link AUD to JPY; the chain does not depend
    /// on the order quotes were supplied in, and takes the one first by code
    /// at each step — through CAD, not USD.
    #[test]
    fn the_chain_does_not_depend_on_insertion_order() {
        let quotes = [
            (pair("AUD", "USD"), 0.66),
            (pair("USD", "CHF"), 0.88),
            (pair("CHF", "JPY"), 178.0),
            (pair("AUD", "CAD"), 0.91),
            (pair("CAD", "EUR"), 0.67),
            (pair("EUR", "JPY"), 170.0),
        ];
        let mut reversed = quotes;
        reversed.reverse();
        let a = FxRates::from_quotes(&quotes).expect("well formed");
        let b = FxRates::from_quotes(&reversed).expect("well formed");
        let ra = a.view::<f64>().rate(pair("AUD", "JPY")).expect("chained");
        let rb = b.view::<f64>().rate(pair("AUD", "JPY")).expect("chained");
        assert_eq!(ra, rb, "the route moved with insertion order");
        let via_cad = 0.91 * 0.67 * 170.0;
        assert!((ra - via_cad).abs() < 1e-12, "{ra} is not the CAD route");
    }

    /// The same exposure with the cross quoted directly moves that rate alone
    /// — which is the difference a risk report should show.
    #[test]
    fn a_quoted_cross_moves_one_rate_not_two() {
        let r = FxRates::from_quotes(&[
            (pair("EUR", "USD"), 1.0850),
            (pair("USD", "JPY"), 157.0),
            (pair("EUR", "JPY"), 170.0),
        ])
        .expect("well formed");
        let seeded = |p: CurrencyPair| -> f64 {
            let i = r
                .parameter_keys()
                .iter()
                .position(|k| *k == p)
                .expect("stored");
            let mut params: Vec<FirstOrderForward<f64>> = r
                .parameters()
                .iter()
                .copied()
                .map(FirstOrderForward::<f64>::from)
                .collect();
            params[i] = FirstOrderForward::with_derivative(r.parameters()[i], 1.0);
            let v = r.view_with(&params).expect("the store's own count");
            v.rate(pair("EUR", "JPY"))
                .expect("quoted")
                .first_derivative()
        };
        assert_eq!(seeded(pair("EUR", "JPY")), 1.0, "the cross must move it");
        assert_eq!(seeded(pair("EUR", "USD")), 0.0, "a leg must not move it");
        assert_eq!(seeded(pair("USD", "JPY")), 0.0, "a leg must not move it");
    }
}

#[cfg(test)]
mod settlement_tests {
    use jiff::civil::Date;

    use super::{CurrencyPair, FxRates};
    use crate::marketdata::MarketDataError;
    use crate::qad::FirstOrderForward;
    use crate::statics::money::Currency;

    fn ccy(s: &str) -> Currency {
        s.parse().expect("a currency")
    }
    fn pair(a: &str, b: &str) -> CurrencyPair {
        CurrencyPair::new(ccy(a), ccy(b))
    }
    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("a date")
    }

    /// A pinned store dates each pair; a reciprocal reads its pair's date.
    #[test]
    fn a_dated_store_answers_either_way_round() {
        let rates = FxRates::from_quotes(&[(pair("EUR", "USD"), 1.05), (pair("GBP", "USD"), 1.25)])
            .expect("well formed")
            .with_settlements(|p| (p.base == ccy("EUR")).then(|| d(2025, 1, 17)));
        assert_eq!(rates.settlement(pair("EUR", "USD")), Some(d(2025, 1, 17)));
        assert_eq!(rates.settlement(pair("USD", "EUR")), Some(d(2025, 1, 17)));
        assert_eq!(rates.settlement(pair("GBP", "USD")), None);
        assert_eq!(rates.settlement(pair("CHF", "USD")), None);
    }

    /// The today rate is the quote carried through the two factors, a
    /// reciprocal is its inverse, an undated pair is the quote itself.
    #[test]
    fn the_today_rate_carries_the_quote_from_its_settlement() {
        let rates = FxRates::from_quotes(&[(pair("EUR", "USD"), 1.05)])
            .expect("well formed")
            .with_settlements(|_| Some(d(2025, 1, 17)));
        let view = rates.view::<f64>();
        let factors = |c: Currency, _: Date| -> Result<f64, MarketDataError> {
            Ok(if c == ccy("USD") { 0.99977 } else { 0.99987 })
        };
        let today = view
            .today_rate(pair("EUR", "USD"), factors)
            .expect("direct");
        assert!((today - 1.05 * 0.99977 / 0.99987).abs() < 1e-12, "{today}");
        let back = view
            .today_rate(pair("USD", "EUR"), factors)
            .expect("reciprocal");
        assert!((back - 1.0 / today).abs() < 1e-12, "{back}");
        let flat = view
            .today_rate(pair("EUR", "USD"), |_, _| Ok::<f64, MarketDataError>(1.0))
            .expect("flat");
        assert!((flat - 1.05).abs() < 1e-15);
        let undated = FxRates::from_quotes(&[(pair("EUR", "USD"), 1.05)]).expect("well formed");
        let same = undated
            .view::<f64>()
            .today_rate(pair("EUR", "USD"), factors)
            .expect("undated");
        assert!((same - 1.05).abs() < 1e-15);
    }

    /// A bridged pair is the cross quote carried from the cross's own spot
    /// date through its two end currencies alone; a pair no route reaches is
    /// missing.
    #[test]
    fn a_bridged_pair_is_the_cross_quote_on_the_cross_s_own_spot_date() {
        let rates = FxRates::from_quotes(&[(pair("EUR", "USD"), 1.05), (pair("GBP", "USD"), 1.25)])
            .expect("well formed")
            .dated(d(2025, 1, 15));
        // EUR/USD off a Wednesday settles the Friday; so does the cross.
        assert_eq!(rates.settlement(pair("EUR", "USD")), Some(d(2025, 1, 17)));
        let cross = rates
            .settlement(pair("EUR", "GBP"))
            .expect("a reachable cross is dated");
        assert_eq!(cross, d(2025, 1, 17));
        assert_eq!(
            rates.settlement(pair("EUR", "CHF")),
            None,
            "no route, no date"
        );
        let view = rates.view::<f64>();
        let mut asked = Vec::new();
        let today = view
            .today_rate(pair("EUR", "GBP"), |c, at| {
                asked.push((c.code().to_owned(), at));
                Ok::<f64, MarketDataError>(if c == ccy("GBP") { 0.9997 } else { 0.9999 })
            })
            .expect("bridged");
        assert!(
            (today - (1.05 / 1.25) * 0.9997 / 0.9999).abs() < 1e-12,
            "{today}"
        );
        asked.sort();
        assert_eq!(
            asked,
            vec![("EUR".to_owned(), cross), ("GBP".to_owned(), cross)],
            "only the end currencies, on the cross's date"
        );
        assert!(matches!(
            view.today_rate(pair("EUR", "CHF"), |_, _| Ok::<f64, MarketDataError>(1.0)),
            Err(MarketDataError::MissingFxRate { .. })
        ));
    }

    /// In a forward mode the factors' derivatives reach the rate.
    #[test]
    fn the_factors_derivatives_reach_the_today_rate() {
        let rates = FxRates::from_quotes(&[(pair("EUR", "USD"), 1.05)])
            .expect("well formed")
            .with_settlements(|_| Some(d(2025, 1, 17)));
        let view = rates.view::<FirstOrderForward<f64>>();
        let today = view
            .today_rate(pair("EUR", "USD"), |c, _| {
                Ok::<FirstOrderForward<f64>, MarketDataError>(if c == ccy("USD") {
                    FirstOrderForward::with_derivative(0.99977, 1.0)
                } else {
                    FirstOrderForward::from(0.99987)
                })
            })
            .expect("direct");
        // d(rate)/d(DF_usd) = 1.05 / DF_eur
        assert!(
            (today.first_derivative() - 1.05 / 0.99987).abs() < 1e-9,
            "{}",
            today.first_derivative()
        );
    }
}
