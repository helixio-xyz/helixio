//! What a position pays over a window, product by product.
//!
//! A P&L across days is cash plus a change in value, and a value holds only
//! what is still to be paid. Everything a value drops inside the window has
//! to appear here, or the P&L loses it.
//!
//! Most products state their payments in a cashflow table. The rest are
//! written out below. **Every product states it**: a new one does not compile
//! until it implements [`Settles`], and one whose settlement cannot be known
//! from the markets in hand is refused rather than counted as nothing.
//!
//! Payments follow the condition each value is struck on: no default, and no
//! early exercise. An option reaching its last exercise date inside the
//! window pays its exercise value.

use jiff::civil::Date;

use crate::cashflows::legs::Leg;
use crate::cashflows::records::converted_cashflow_records;
use crate::core::sides::TradeSide;
use crate::instruments::asset_swap::AssetSwap;
use crate::instruments::bonds::FixedRateBond;
use crate::instruments::cap_floor::CapFloorKind;
use crate::instruments::credit_linked::LegRole;
use crate::instruments::equity::EquityOption;
use crate::instruments::fx::{FxExotic, FxForward, FxOption, FxPayoff, Settlement};
use crate::instruments::{AnyInstrument, Product};
use crate::market::context::{PricingError, PricingView};
use crate::market::frame::{Column, Records};
use crate::market::store::{MarketContext, collateral_currency_of};
use crate::marketdata::fixings::{FixingSource, equity_key};
use crate::marketdata::fx::CurrencyPair;
use crate::models::analytic::OptionKind;
use crate::statics::money::Currency;

/// One payment to the holder of one unit; negative is paid away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Payment {
    pub(super) date: Date,
    pub(super) amount: f64,
    pub(super) currency: Currency,
}

/// The window and the markets a settlement is read on. `close` is the market
/// at the window's end when it is known; without one the settlement is a
/// forecast from `before`, with spots held.
#[derive(Clone, Copy)]
struct Window<'m> {
    before: &'m MarketContext,
    close: Option<&'m MarketContext>,
    from: Date,
    to: Date,
}

impl Window<'_> {
    /// Whether a payment on `date` falls inside: after the start, by the end.
    /// A value holds nothing paid on or before its own date.
    fn pays(&self, date: Date) -> bool {
        self.from < date && date <= self.to
    }

    /// The same for the exchange opening a purchase, which a value still
    /// holds on the day itself.
    fn opens(&self, date: Date) -> bool {
        self.from <= date && date < self.to
    }

    /// The level an option settles on at `date`: its published fixing, else
    /// `read` off the market of that day. A forecast reads `before`. A past
    /// date nothing was published for is `None`.
    fn level(
        &self,
        date: Date,
        published: impl Fn(&MarketContext) -> Result<Option<f64>, PricingError>,
        read: impl Fn(&MarketContext) -> Result<f64, PricingError>,
    ) -> Result<Option<f64>, PricingError> {
        for market in self.close.into_iter().chain([self.before]) {
            if let Some(level) = published(market)? {
                return Ok(Some(level));
            }
        }
        match self.close {
            None => read(self.before).map(Some),
            Some(close) if close.reference_date() == date => read(close).map(Some),
            Some(_) => Ok(None),
        }
    }

    /// The market an exercise on `expiry` is valued on, or a refusal where
    /// the window ran past the expiry and no market of that day is held.
    fn exercise_market(
        &self,
        expiry: Date,
        product: &'static str,
    ) -> Result<&MarketContext, PricingError> {
        match self.close {
            None => Ok(self.before),
            Some(close) if close.reference_date() == expiry => Ok(close),
            Some(_) => Err(refused(
                "a P&L window running past the expiry (explain to the expiry date first)",
                product,
            )),
        }
    }
}

fn refused(entry_point: &'static str, product: &'static str) -> PricingError {
    PricingError::UnsupportedForProduct {
        entry_point,
        product,
    }
}

/// What one unit of `instrument` pays after `before`'s date and up to `to`.
///
/// # Errors
/// Whatever projecting a payment reports, and
/// [`PricingError::UnsupportedForProduct`] where the product settles inside
/// the window for an amount these markets do not determine.
pub(super) fn payments(
    instrument: &AnyInstrument,
    before: &MarketContext,
    to: Date,
    close: Option<&MarketContext>,
) -> Settled {
    let window = Window {
        before,
        close,
        from: before.reference_date(),
        to,
    };
    paid(instrument, &window)
}

type Settled = Result<Vec<Payment>, PricingError>;

fn paid(instrument: &AnyInstrument, w: &Window<'_>) -> Settled {
    crate::instruments::dispatch!(instrument, product => product.settled(instrument, w))
}

/// How a product settles. There is no default: a new product states it here.
trait Settles {
    /// What one unit pays inside `w`. `this` is the product as booked, which
    /// is what resolves it against a market.
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled;

    /// The prints that decide what it pays after `from` and by `to`, where
    /// neither end's market can stand in for them. An explain asks its
    /// source for these. Empty where it settles on nothing published.
    fn settles_on(&self, _from: Date, _to: Date) -> Vec<(String, Date)> {
        Vec::new()
    }
}

/// The prints `instrument` settles on inside the window: see
/// [`Settles::settles_on`].
pub(super) fn prints(instrument: &AnyInstrument, from: Date, to: Date) -> Vec<(String, Date)> {
    crate::instruments::dispatch!(instrument, product => product.settles_on(from, to))
}

/// The keys an FX settlement reads on `date` and pays on `pays`, if it does
/// both inside the window with the window running past `date`.
fn fx_prints(
    source: Option<&FixingSource>,
    (base, quote): (Currency, Currency),
    date: Date,
    pays: Date,
    (from, to): (Date, Date),
) -> Vec<(String, Date)> {
    if !(from < pays && pays <= to && from < date && date < to) {
        return Vec::new();
    }
    let keys = match source {
        Some(source) => source.keys().into_iter().map(str::to_owned).collect(),
        None if base.code() == "USD" => vec![FixingSource::usd_key(quote.code())],
        None if quote.code() == "USD" => vec![FixingSource::usd_key(base.code())],
        None => vec![format!("FX-{}{}", base.code(), quote.code())],
    };
    keys.into_iter().map(|key| (key, date)).collect()
}

/// As [`fx_prints`], for an equity option read and paid on its expiry.
fn equity_prints(o: &EquityOption, from: Date, to: Date) -> Vec<(String, Date)> {
    if from < o.expiry && o.expiry < to {
        vec![(equity_key(&o.name), o.expiry)]
    } else {
        Vec::new()
    }
}

impl<T: Settles> Settles for Box<T> {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        (**self).settled(this, w)
    }
    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        (**self).settles_on(from, to)
    }
}

/// Products whose cashflow table is their settlement.
macro_rules! as_tabled {
    ($($product:ty),+ $(,)?) => { $(
        impl Settles for $product {
            fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
                tabled(this, w)
            }
        }
    )+ };
}
as_tabled!(
    crate::VanillaSwap,
    crate::OvernightIndexedSwap,
    crate::CreditDefaultSwap,
    crate::instruments::credit::ConfiguredCds,
    crate::instruments::credit::IndexCreditDefaultSwap,
    crate::instruments::rates::ForwardRateAgreement,
    crate::instruments::rates::ZeroCouponSwap,
    crate::instruments::rates::ZeroCouponInflationSwap,
    crate::instruments::rates::TenorBasisSwap,
    crate::instruments::rates::CrossCurrencySwap,
    crate::instruments::repo::Repo,
    crate::instruments::repo::OpenRepo,
    crate::instruments::repo::SecuritiesLoan,
    crate::instruments::repo::TriPartyRepo,
    crate::instruments::fee::Fee,
    crate::instruments::money_market::MoneyMarket,
    crate::instruments::mortgage::MortgagePool,
);

/// Products whose value loses nothing by being paid: a margined position
/// keeps its gain since the trade, a tranche or basket keeps its past
/// premiums, and a curve pin is not a position.
macro_rules! keeps_its_value {
    ($($product:ty),+ $(,)?) => { $(
        impl Settles for $product {
            fn settled(&self, _: &AnyInstrument, _: &Window<'_>) -> Settled {
                Ok(Vec::new())
            }
        }
    )+ };
}
keeps_its_value!(
    crate::instruments::rates::RateFuture,
    crate::instruments::bond_derivatives::BondFuturePosition,
    crate::instruments::bond_derivatives::BondFutureOption,
    crate::instruments::credit::CdoTranche,
    crate::instruments::credit::NthToDefaultSwap,
    crate::instruments::curve_pin::CurvePin,
);

/// `amount` on `date` where the window pays it, in `this` product's currency.
fn due(this: &AnyInstrument, date: Date, amount: f64, w: &Window<'_>) -> Vec<Payment> {
    if w.pays(date) {
        vec![Payment {
            date,
            amount,
            currency: this.currency(),
        }]
    } else {
        Vec::new()
    }
}

/// The payments `instrument`'s cashflow table states.
fn tabled(instrument: &AnyInstrument, w: &Window<'_>) -> Settled {
    rows(
        &settlement_records(instrument, w.before, w.close)?,
        instrument.product_name(),
        w.to,
    )
}

// Tabled once the credit or the option is set aside: the schedule is what is
// paid while the issuer survives and nothing is exercised.

impl Settles for crate::instruments::bonds::InflationLinkedBond {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut plain = self.clone();
        plain.issuer = None;
        tabled(&plain.into(), w)
    }
}

impl Settles for crate::instruments::structured::StructuredNote {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut plain = self.clone();
        plain.issuer = None;
        tabled(&plain.into(), w)
    }
}

impl Settles for crate::instruments::financing::BondForward {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut plain = self.clone();
        plain.knockout_issuer = None;
        tabled(&plain.into(), w)
    }
}

impl Settles for crate::instruments::financing::BondTotalReturnSwap {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut plain = self.clone();
        plain.issuers.clear();
        for constituent in &mut plain.basket.constituents {
            constituent.issuer = None;
        }
        tabled(&plain.into(), w)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        if self.requires_settlement_fixings() {
            self.settlement_fixings(from, to)
        } else {
            Vec::new()
        }
    }
}

impl Settles for crate::instruments::money_market::CreditLinkedMoneyMarket {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        tabled(&self.money_market.clone().into(), w)
    }
}

impl Settles for crate::instruments::money_market::CallableMoneyMarket {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        tabled(&self.money_market.clone().into(), w)
    }
}

impl Settles for crate::instruments::swaptions::CallableSwap {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        tabled(&self.swap.as_instrument(), w)
    }
}

impl Settles for crate::instruments::bonds::FloatingRateNote {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut plain = self.clone();
        (plain.issuer, plain.cap, plain.floor) = (None, None, None);
        (plain.cap_strip, plain.floor_strip) = (None, None);
        let mut out = tabled(&plain.into(), w)?;
        // A capped coupon is the plain one less its caplet; a floored one,
        // plus its floorlet.
        for (strip, sign) in [(&self.cap_strip, -1.0), (&self.floor_strip, 1.0)] {
            if let Some(strip) = strip {
                out.extend(this.priced(w.before, |_, view| {
                    optionlets(
                        &strip.leg,
                        strip.strike,
                        strip.kind,
                        sign,
                        self.currency,
                        view,
                        w,
                    )
                })?);
            }
        }
        Ok(out)
    }
}

// Bonds, from their own flows.

impl Settles for crate::instruments::bonds::CallableBond {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        Ok(bond_payments(&self.bond, w.from, w))
    }
}

impl Settles for crate::instruments::contingent::CatastropheBond {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        Ok(bond_payments(&self.bond, w.from, w))
    }
}

impl Settles for crate::instruments::contingent::ConvertibleBond {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut out = bond_payments(&self.bond, w.from, w);
        out.extend(equity_option(&self.conversion, w)?);
        Ok(out)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        equity_prints(&self.conversion, from, to)
    }
}

impl Settles for crate::instruments::contingent::LatticeConvertible {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut out = bond_payments(&self.bond, w.from, w);
        out.extend(equity_option(&self.conversion, w)?);
        Ok(out)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        equity_prints(&self.conversion, from, to)
    }
}

impl Settles for crate::instruments::pik::PaymentInKindBond {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        let redemption = self.redemption_per_100() * self.bond.face / 100.0;
        Ok(due(this, self.bond.maturity(), redemption, w))
    }
}

impl Settles for crate::instruments::bonds::zero_coupon::ZeroCouponBond {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        let face = self.position.sign() * self.face;
        let mut out = due(this, self.maturity, face, w);
        if w.opens(self.settlement) {
            out.push(Payment {
                date: self.settlement,
                amount: -face * self.price(),
                currency: self.currency,
            });
        }
        Ok(out)
    }
}

impl Settles for crate::instruments::credit::CreditLinkedNote {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        this.priced(w.before, |_, view| {
            let side = self.position.sign();
            let mut out = due(this, self.cds.maturity(), self.cds.notional * side, w);
            for coupon in self.cds.premium.coupons() {
                if w.pays(coupon.payment_date()) {
                    let flow = coupon.project_with(view, &view.fixings, view.as_of)?;
                    out.extend(due(this, flow.date, flow.amount * side, w));
                }
            }
            Ok(out)
        })
    }
}

impl Settles for crate::instruments::credit_linked::CreditLinkedSwap {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        this.priced(w.before, |_, view| {
            let mut out = Vec::new();
            for (role_leg, currency) in self.legs.iter().zip(self.leg_currencies()) {
                match role_leg.role {
                    LegRole::Independent | LegRole::Contingent => {
                        out.extend(leg_payments(&role_leg.leg, *currency, view, w)?);
                    }
                    // Paid on a default, which these payments exclude.
                    LegRole::Default | LegRole::Recovery => {}
                }
            }
            Ok(out)
        })
    }
}

// Asset swaps.

impl Settles for crate::instruments::asset_swap::AssetSwap {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        let currency = this.currency();
        this.priced(w.before, |_, view| asset_swap(self, currency, 1.0, view, w))
    }
}

impl Settles for crate::instruments::asset_swap::CrossCurrencyAssetSwap {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        this.priced(w.before, |_, view| {
            asset_swap(&self.package, self.float_currency, self.fx_rate, view, w)
        })
    }
}

impl Settles for crate::instruments::repack::RepackNote {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        let swap = &self.swap;
        let owed = w.opens(swap.start)
            || swap.float_schedule[1..].iter().any(|d| w.pays(*d))
            || !bond_payments(&swap.bond.bond, w.from.max(swap.start), w).is_empty();
        nothing_unless(
            owed,
            "cash paid over a window with a payment due",
            this.product_name(),
        )
    }
}

// Swaps and strips on rates and inflation.

impl Settles for crate::instruments::cap_floor::InterestRateCapFloor {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        this.priced(w.before, |_, view| {
            optionlets(
                &self.leg,
                self.strike,
                self.kind,
                1.0,
                self.currency,
                view,
                w,
            )
        })
    }
}

impl Settles for crate::instruments::yoy_cap_floor::YoyInflationCapFloor {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        this.priced(w.before, |_, view| {
            optionlets(
                &self.leg,
                self.strike,
                self.kind,
                1.0,
                self.currency,
                view,
                w,
            )
        })
    }
}

impl Settles for crate::instruments::cpi_cap_floor::ZeroCouponInflationCapFloor {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        let date = self.payment_date();
        if !w.pays(date) {
            return Ok(Vec::new());
        }
        let ratio = this.priced(w.before, |_, view| self.index_ratio(view))?;
        let payoff = intrinsic(option_kind(self.kind), ratio, self.ratio_strike());
        Ok(due(this, date, self.notional * payoff, w))
    }
}

impl Settles for crate::instruments::rates::YoyInflationSwap {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        if !self.dates[1..]
            .iter()
            .any(|d| w.pays(self.payment_date(*d)))
        {
            return Ok(Vec::new());
        }
        let payments = this.priced(w.before, |_, view| self.projected_payments(view))?;
        Ok(payments
            .into_iter()
            .flat_map(|(date, amount)| due(this, date, amount, w))
            .collect())
    }
}

impl Settles for crate::market::cms::CmsSwap {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        this.priced(w.before, |_, view| {
            let mut out = leg_payments(&self.other, this.currency(), view, w)?;
            for (at, period) in self.periods.iter().enumerate() {
                if w.pays(period.accrual_end) {
                    let accrued = self.notional * period.year_fraction * self.direction.sign();
                    let amount = accrued * self.period_rate(at, view)?;
                    out.extend(due(this, period.accrual_end, amount, w));
                }
            }
            Ok(out)
        })
    }
}

// FX and equity.

impl Settles for FxForward {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        fx_forward(self, w)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        fx_forward_prints(self, from, to)
    }
}

impl Settles for crate::instruments::fx::FxSwap {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut out = fx_forward(self.near(), w)?;
        out.extend(fx_forward(self.far(), w)?);
        Ok(out)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        let mut out = fx_forward_prints(self.near(), from, to);
        out.extend(fx_forward_prints(self.far(), from, to));
        out
    }
}

impl Settles for FxOption {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        fx_option(this, self, w)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        let (source, date) = match &self.settlement {
            Settlement::Cash {
                index, fixing_date, ..
            } => (Some(index), *fixing_date),
            Settlement::Physical if self.exercise_decision.is_some() => return Vec::new(),
            Settlement::Physical => (None, self.expiry),
        };
        let pair = (self.base, self.quote);
        fx_prints(source, pair, date, self.delivery, (from, to))
    }
}

impl Settles for FxExotic {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        fx_exotic(this, self, w)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        let o = &self.option;
        fx_prints(None, (o.base, o.quote), o.expiry, o.expiry, (from, to))
    }
}

impl Settles for crate::instruments::straddle::Straddle {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        let mut out = paid(&self.first, w)?;
        out.extend(paid(&self.second, w)?);
        Ok(out)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        let mut out = prints(&self.first, from, to);
        out.extend(prints(&self.second, from, to));
        out
    }
}

fn asset_print(name: &str, expiry: Date, w: &Window<'_>) -> Result<f64, PricingError> {
    let key = equity_key(name);
    let level = w.level(
        expiry,
        |market| Ok(market.try_fixing(&key, expiry)),
        |market| {
            market
                .equity_spot(name)
                .ok_or_else(|| PricingError::MissingEquitySpot {
                    name: name.to_owned(),
                })
        },
    )?;
    let spot = match level {
        Some(spot) => spot,
        None => w.close.unwrap_or(w.before).fixing(&key, expiry)?,
    };
    Ok(spot)
}

impl Settles for crate::BasketOption {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        if !w.pays(self.expiry) {
            return Ok(Vec::new());
        }
        let prices = self
            .assets
            .iter()
            .map(|a| asset_print(&a.name, self.expiry, w).map(|s| s * a.weight))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(vec![Payment {
            date: self.expiry,
            amount: self.cash(&prices, 1.),
            currency: self.currency,
        }])
    }
    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        if from < self.expiry && self.expiry < to {
            self.names
                .iter()
                .map(|n| (equity_key(n), self.expiry))
                .collect()
        } else {
            Vec::new()
        }
    }
}

impl Settles for EquityOption {
    fn settled(&self, _: &AnyInstrument, w: &Window<'_>) -> Settled {
        equity_option(self, w)
    }

    fn settles_on(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        equity_prints(self, from, to)
    }
}

impl Settles for crate::instruments::financing::EquityTotalReturnSwap {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        nothing_unless(
            self.reset_schedule[1..].iter().any(|d| w.pays(*d)),
            "cash paid over a window containing a reset",
            this.product_name(),
        )
    }
}

// Options into a swap or a bond, paid their exercise value: what the delivered
// position is worth is not in the option's own value.

impl Settles for crate::instruments::swaptions::EuropeanSwaption {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        if !w.pays(self.expiry) {
            return Ok(Vec::new());
        }
        let market = w.exercise_market(self.expiry, this.product_name())?;
        let value = this.priced(market, |_, view| self.exercise_value(view))?;
        Ok(due(this, self.expiry, value, w))
    }
}

impl Settles for crate::instruments::bond_derivatives::BondOption {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        if !w.pays(self.expiry) {
            return Ok(Vec::new());
        }
        let market = w.exercise_market(self.expiry, this.product_name())?;
        let value = this.priced(market, |_, view| self.exercise_value(view))?;
        Ok(due(this, self.expiry, value, w))
    }
}

impl Settles for crate::instruments::swaptions::BermudanSwaption {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        nothing_unless(
            self.exercise_dates.iter().max().is_some_and(|d| w.pays(*d)),
            "cash paid over a window containing its last exercise date",
            this.product_name(),
        )
    }
}

impl Settles for crate::instruments::contingent::FloatFloatSwaption {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        nothing_unless(
            w.pays(self.expiry),
            "cash paid over a window containing its expiry",
            this.product_name(),
        )
    }
}

impl Settles for crate::instruments::credit::CreditDefaultSwapOption {
    fn settled(&self, this: &AnyInstrument, w: &Window<'_>) -> Settled {
        nothing_unless(
            w.pays(self.expiry),
            "cash paid over a window containing its expiry",
            this.product_name(),
        )
    }
}

/// Nothing paid, or the refusal of a product that settles in the window for
/// an amount the markets in hand do not determine.
fn nothing_unless(due: bool, entry_point: &'static str, product: &'static str) -> Settled {
    if due {
        Err(refused(entry_point, product))
    } else {
        Ok(Vec::new())
    }
}

/// The rows of a cashflow table paid by `to`, signed by side. A table holds
/// nothing paid on or before its own market's date.
fn rows(table: &Records, product: &'static str, to: Date) -> Settled {
    let malformed = |detail: String| PricingError::MalformedDeclaration { product, detail };
    let (
        Some(Column::Date(dates)),
        Some(Column::Number(amounts)),
        Some(Column::Text(sides)),
        Some(Column::Text(currencies)),
    ) = (
        table.column("payment_date"),
        table.column("amount"),
        table.column("direction"),
        table.column("currency"),
    )
    else {
        return Err(malformed(
            "its cashflow table states no payment date, amount, direction or currency".to_owned(),
        ));
    };
    let mut out = Vec::new();
    for (((date, amount), side), currency) in dates.iter().zip(amounts).zip(sides).zip(currencies) {
        // A row with no amount pays nothing itself: a reset of an
        // accumulating leg, whose one payment is a row of its own.
        let Some(date) = date.filter(|date| *date <= to && !amount.is_nan()) else {
            continue;
        };
        out.push(Payment {
            date,
            amount: if side == "pay" { -amount } else { *amount },
            currency: currency.parse().map_err(|_| {
                malformed(format!("a cashflow row's currency {currency} is not one"))
            })?,
        });
    }
    Ok(out)
}

/// `instrument`'s cashflow table as its settlements read it.
fn settlement_records(
    instrument: &AnyInstrument,
    before: &MarketContext,
    close: Option<&MarketContext>,
) -> Result<Records, PricingError> {
    // Settlements use full contractual interest even when the book
    // reports only the accrued funding balance at each close.
    let contractual;
    let instrument = match instrument {
        AnyInstrument::BondTotalReturnSwap(swap)
            if swap.funding_valuation == crate::FundingValuation::Accrual =>
        {
            let mut full = swap.clone();
            full.funding_valuation = crate::FundingValuation::Mtm;
            contractual = AnyInstrument::BondTotalReturnSwap(full);
            &contractual
        }
        other => other,
    };
    // Realized resets use published closes when available. Carry and
    // roll remains a forecast conditional on the starting market.
    match instrument {
        AnyInstrument::BondTotalReturnSwap(swap) if close.is_some() => {
            if let Some(after) = close
                && swap.requires_settlement_fixings()
            {
                for (key, day) in
                    swap.settlement_fixings(before.reference_date(), after.reference_date())
                {
                    if day < before.reference_date() {
                        before.fixing(&key, day)?;
                    } else if before.try_fixing(&key, day).is_none() {
                        after.fixing(&key, day)?;
                    }
                }
            }
            instrument.priced(before, |_, view| {
                crate::market::records::bond_trs_records(swap, view, close)
            })
        }
        _ => instrument.cashflow_records(before),
    }
}

/// One leg's payments in the window, projected on `view`.
fn leg_payments(
    leg: &Leg,
    currency: Currency,
    view: &PricingView<'_, f64>,
    w: &Window<'_>,
) -> Settled {
    let table =
        converted_cashflow_records(&[leg], &view.disc, view, &view.fixings, view.as_of, &[])?;
    let mut out = rows(&table, "Leg", w.to)?;
    for payment in &mut out {
        payment.currency = currency;
    }
    Ok(out)
}

/// What `bond` pays the holder from `cut` to the window's end.
///
/// Entitlement, not payment, as a repo counts its window: a coupon and a
/// principal paydown paid after `cut` and by the end, less a coupon the holder
/// forwent by buying ex-dividend at `cut`; and a coupon paid after the end that
/// the bond has gone ex by then, since its value there no longer holds it
/// and the holder is still owed it. That is the cut the bond's own value
/// makes at either date, so value and cash together lose no coupon.
fn bond_payments(bond: &FixedRateBond, cut: Date, w: &Window<'_>) -> Vec<Payment> {
    if cut >= w.to {
        return Vec::new();
    }
    let gone_ex_by_end = bond.forgone_coupon_date(w.to);
    bond.accrued_coupons_and_principal_per_100(cut)
        .into_iter()
        .filter_map(|(accrual_end, paid, coupon, principal)| {
            let per_100 = if paid <= w.to {
                coupon + principal
            } else if gone_ex_by_end == Some(accrual_end) {
                coupon
            } else {
                return None;
            };
            Some(Payment {
                date: paid.min(w.to),
                amount: per_100 * bond.face / 100.0,
                currency: bond.currency,
            })
        })
        .collect()
}

/// An asset swap's exchanges: the opening one on its start, the floating
/// coupons and closing notional, and the bond's flows paid away. The floating
/// side pays `currency` at `fx` units per bond unit.
fn asset_swap(
    s: &AssetSwap,
    currency: Currency,
    fx: f64,
    view: &PricingView<'_, f64>,
    w: &Window<'_>,
) -> Settled {
    let sign = s.sign();
    let notional = s.annuity_notional() * fx;
    let mut out = Vec::new();
    let mut floating = |date, amount: f64| {
        out.push(Payment {
            date,
            amount: amount * sign,
            currency,
        });
    };
    if w.opens(s.start) {
        floating(s.start, s.proceeds() * fx - notional);
    }
    for coupon in s.floating.coupons() {
        if w.pays(coupon.payment_date()) {
            let flow = coupon.project_with(view, &view.fixings, view.as_of)?;
            let spread = s.spread * coupon.notional() * coupon.year_fraction();
            floating(flow.date, (flow.amount + spread) * notional);
        }
    }
    if let Some(&end) = s.float_schedule.last()
        && w.pays(end)
    {
        floating(end, notional);
    }
    for flow in bond_payments(&s.bond.bond, w.from.max(s.start), w) {
        out.push(Payment {
            amount: -flow.amount * sign,
            ..flow
        });
    }
    Ok(out)
}

fn intrinsic(kind: OptionKind, level: f64, strike: f64) -> f64 {
    ((level - strike) * kind.sign()).max(0.0)
}

fn option_kind(kind: CapFloorKind) -> OptionKind {
    match kind {
        CapFloorKind::Cap => OptionKind::Call,
        CapFloorKind::Floor => OptionKind::Put,
    }
}

/// A strip's payoffs paid in the window, each on its coupon's rate as `view`
/// projects it or its fixing once observed.
fn optionlets(
    leg: &Leg,
    strike: f64,
    kind: CapFloorKind,
    sign: f64,
    currency: Currency,
    view: &PricingView<'_, f64>,
    w: &Window<'_>,
) -> Settled {
    let mut out = Vec::new();
    for coupon in leg.coupons() {
        if !w.pays(coupon.payment_date()) {
            continue;
        }
        let flow = coupon.project_with(view, &view.fixings, view.as_of)?;
        let struck = strike * coupon.notional() * coupon.year_fraction();
        out.push(Payment {
            date: flow.date,
            amount: sign * intrinsic(option_kind(kind), flow.amount, struck),
            currency,
        });
    }
    Ok(out)
}

/// The pair's rate on `date`, quote per base: off `source`, or off the pair's
/// own series where the contract names none. See [`Window::level`].
fn fx_level(
    source: Option<&FixingSource>,
    base: Currency,
    quote: Currency,
    date: Date,
    collateral: Currency,
    w: &Window<'_>,
) -> Result<f64, PricingError> {
    let own = [(base, quote), (quote, base)]
        .map(|(a, b)| FixingSource::Single(format!("FX-{}{}", a.code(), b.code())));
    let sources = source.map_or(&own[..], std::slice::from_ref);
    let level = w.level(
        date,
        |market| {
            for source in sources {
                // Asked as of its own date, a missing print is absent, not an error.
                let read = market.fixings().view::<f64>().observe_for_pair(
                    source,
                    base.code(),
                    quote.code(),
                    date,
                    date,
                )?;
                if read.is_some() {
                    return Ok(read);
                }
            }
            Ok(None)
        },
        |market| market.fx_rate_today_under(CurrencyPair::new(base, quote), collateral),
    )?;
    match level {
        Some(level) => Ok(level),
        // Nothing published: the read that names what is missing.
        None => Err(w
            .close
            .unwrap_or(w.before)
            .fixing(sources[0].keys()[0], date)
            .map_or_else(PricingError::from, |_| {
                refused("a settlement fixing that cannot be read", "FxForward")
            })),
    }
}

fn fx_forward_prints(f: &FxForward, from: Date, to: Date) -> Vec<(String, Date)> {
    match &f.settlement {
        Settlement::Physical => Vec::new(),
        Settlement::Cash {
            index, fixing_date, ..
        } => fx_prints(
            Some(index),
            (f.base, f.quote),
            *fixing_date,
            f.value_date,
            (from, to),
        ),
    }
}

fn fx_forward(f: &FxForward, w: &Window<'_>) -> Settled {
    if !w.pays(f.value_date) {
        return Ok(Vec::new());
    }
    let pay = |amount, currency| Payment {
        date: f.value_date,
        amount,
        currency,
    };
    Ok(match &f.settlement {
        Settlement::Physical => vec![pay(f.base_amount, f.base), pay(f.quote_amount, f.quote)],
        Settlement::Cash {
            index,
            fixing_date,
            settle,
        } => {
            let instrument = AnyInstrument::FxForward(f.clone());
            let collateral = collateral_currency_of(&instrument, *settle);
            let fixing = fx_level(Some(index), f.base, f.quote, *fixing_date, collateral, w)?;
            vec![pay(
                if *settle == f.quote {
                    fixing * f.base_amount + f.quote_amount
                } else {
                    f.quote_amount / fixing + f.base_amount
                },
                *settle,
            )]
        }
    })
}

fn fx_option(instrument: &AnyInstrument, o: &FxOption, w: &Window<'_>) -> Settled {
    if !w.pays(o.delivery) || o.exercise_decision == Some(false) {
        return Ok(Vec::new());
    }
    let pay = |amount, currency| Payment {
        date: o.delivery,
        amount,
        currency,
    };
    let strike = instrument.priced(w.before, |_, view| o.strike_on(view))?;
    let collateral = collateral_currency_of(instrument, o.currency());
    if let Settlement::Cash {
        index,
        fixing_date,
        settle,
    } = &o.settlement
    {
        let fixing = fx_level(Some(index), o.base, o.quote, *fixing_date, collateral, w)?;
        let payoff = o.notional_base * intrinsic(o.kind, fixing, strike);
        let paid = if *settle == o.quote {
            payoff
        } else {
            payoff / fixing
        };
        return Ok(vec![pay(paid, *settle)]);
    }
    // Exercised already: a forward to the delivery, both currencies due. With
    // no decision recorded, exercised where `before` values it as such.
    let exchanged = match o.exercise_decision {
        Some(_) => true,
        None if o.barrier.is_some() => {
            return Err(refused(
                "delivery of a barrier option without a recorded exercise decision",
                "FxOption",
            ));
        }
        None if o.expiry <= w.from => {
            if instrument.npv(w.before)? == 0.0 {
                return Ok(Vec::new());
            }
            true
        }
        None => false,
    };
    if exchanged {
        let base = o.kind.sign() * o.notional_base;
        return Ok(vec![pay(base, o.base), pay(-base * strike, o.quote)]);
    }
    // Expired inside the window: worth its payoff at the expiry's rate.
    let rate = fx_level(None, o.base, o.quote, o.expiry, collateral, w)?;
    Ok(vec![pay(
        o.notional_base * intrinsic(o.kind, rate, strike),
        o.quote,
    )])
}

fn fx_exotic(instrument: &AnyInstrument, x: &FxExotic, w: &Window<'_>) -> Settled {
    let o = &x.option;
    if !w.pays(o.expiry) {
        return Ok(Vec::new());
    }
    if matches!(x.payoff, FxPayoff::GeometricAsian) {
        // The average it settles on is nowhere recorded.
        return Err(refused(
            "cash paid over a window containing an average-rate expiry",
            "FxExotic",
        ));
    }
    let strike = instrument.priced(w.before, |_, view| o.strike_on(view))?;
    let collateral = collateral_currency_of(instrument, o.quote);
    let rate = fx_level(None, o.base, o.quote, o.expiry, collateral, w)?;
    let payoff = intrinsic(o.kind, rate, strike);
    let per_unit = match x.payoff {
        FxPayoff::Digital => f64::from(u8::from(payoff > 0.0)),
        FxPayoff::Quanto { conversion, .. } => payoff * conversion,
        FxPayoff::GeometricAsian => unreachable!("refused above"),
    };
    Ok(vec![Payment {
        date: o.expiry,
        amount: o.notional_base * per_unit,
        currency: instrument.currency(),
    }])
}

fn equity_option(o: &EquityOption, w: &Window<'_>) -> Settled {
    if !w.pays(o.expiry) {
        return Ok(Vec::new());
    }
    if o.barrier.is_some() {
        // Whether the barrier was touched on the way is nowhere recorded.
        return Err(refused(
            "cash paid over a window containing a barrier option's expiry",
            "EquityOption",
        ));
    }
    let spot = asset_print(&o.name, o.expiry, w)?;
    Ok(vec![Payment {
        date: o.expiry,
        amount: o.quantity * intrinsic(o.kind, spot, o.strike),
        currency: o.currency,
    }])
}

/// Value and cash together lose nothing.
///
/// On a market where nothing carries — zero rates, no hazard, no volatility,
/// spots and prices still — a position's value falls by exactly what it pays,
/// whatever the product. The test values each product at both ends of a
/// window with its own pricer and compares the fall against [`payments`], so
/// a payment left out here, or one the value still holds, fails for the
/// product it belongs to.
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::curves::family::Curve;
    use crate::curves::inflation::{Inflation, LevelInterpolation, PiecewiseInflation};
    use crate::curves::survival::{FlatHazard, Survival};
    use crate::market::context::{
        CollateralSpec, hull_white_mean_reversion_label, hull_white_sigma_label,
    };
    use crate::market::product_differential as fixture;
    use crate::marketdata::base_correlation::BaseCorrelation;
    use crate::marketdata::credit_vol::CreditVolSurface;
    use crate::marketdata::fixings::FixingStore;
    use crate::marketdata::future_option_vol::FutureOptionVolSurface;
    use crate::marketdata::fx::FxRates;
    use crate::marketdata::fx_vol::{DeltaConvention, FxVolSmile, FxVolSurface};
    use crate::marketdata::inflation_vol::{CpiVolSurface, YoyVolSurface};
    use crate::marketdata::rate_vol::{RateVolSurface, VolConvention};
    use crate::statics::daycounts::DayCountFraction;
    use crate::trading::Book;
    use crate::{FxExotic, Side};

    const STILL: f64 = 1e-7;
    const SPOT: f64 = 1.08;
    const EQUITY_SPOT: f64 = 104.0;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("a date")
    }
    fn ccy(code: &str) -> Currency {
        code.parse().expect("a currency")
    }

    /// The fixture's market at `as_of` with nothing in it that moves.
    #[allow(clippy::too_many_lines, reason = "a list of fixtures")]
    fn still(as_of: Date) -> MarketContext {
        let (usd, eur) = (ccy("USD"), ccy("EUR"));
        let zero =
            Arc::new(Curve::flat(as_of, 0.0, DayCountFraction::Act365Fixed).expect("a flat curve"));
        let alive = Arc::new(Survival::FlatHazard(
            FlatHazard::new(as_of, 0.0, DayCountFraction::Act365Fixed).expect("no hazard"),
        ));
        let level = |date| (date, 300.0);
        let inflation = PiecewiseInflation::new(
            as_of,
            &[level(d(2025, 9, 1)), level(d(2045, 1, 1))],
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("a level");
        let rate_vols = || {
            RateVolSurface::new(
                vec![1.0, 5.0],
                vec![2.0, 10.0],
                &[vec![STILL; 2], vec![STILL; 2]],
                VolConvention::Normal,
            )
            .expect("a surface")
        };
        let price_vols =
            || FutureOptionVolSurface::flat(as_of, STILL, VolConvention::Lognormal).expect("flat");
        let smile = || FxVolSmile::from_quotes(STILL, 0.0, 0.0).expect("flat");
        let fx_vols = FxVolSurface::new(
            CurrencyPair::new(eur, usd),
            DeltaConvention::Fwd,
            as_of,
            vec![(d(2040, 1, 1), smile()), (d(2041, 1, 1), smile())],
        )
        .expect("a surface");
        // Every print at the level the curves hold, and none after `as_of`.
        let mut prints = Vec::new();
        for day in (0..).map(|n| d(2025, 9, 1) + jiff::Span::new().days(n)) {
            if day > as_of {
                break;
            }
            for index in [
                fixture::IDX,
                fixture::EUR3M,
                fixture::EUR6M,
                "EUR-ESTR",
                "EUR-EURIBOR-6M-IRS-10Y",
            ] {
                prints.push((index, day, 0.0));
            }
            prints.push(("EQ-SECOND", day, 108.));
            prints.push(("EQ-ACME-EQ", day, EQUITY_SPOT));
            prints.push(("FX-EURUSD", day, SPOT));
            if day.day() == 1 {
                prints.push((fixture::PRICE_INDEX, day, 300.0));
            }
        }
        let mut market = MarketContext::new(as_of)
            .with_fx_rates(
                FxRates::from_quotes(&[(CurrencyPair::new(eur, usd), SPOT)]).expect("a rate"),
            )
            .with_inflation_curve(
                fixture::PRICE_INDEX,
                Arc::new(Inflation::Piecewise(inflation)),
            )
            .with_fx_vols(fx_vols)
            .with_bond_yield_vols("USD", rate_vols())
            .with_yoy_vols(
                fixture::PRICE_INDEX,
                YoyVolSurface::flat(STILL, VolConvention::Normal).expect("flat"),
            )
            .with_cpi_vols(
                fixture::PRICE_INDEX,
                CpiVolSurface::flat(STILL, VolConvention::Lognormal).expect("flat"),
            )
            .with_fixings(FixingStore::from_observations(&prints).expect("prints"))
            .with_equity_spot("SECOND", 108.)
            .expect("second spot")
            .with_equity_spot(fixture::EQUITY, EQUITY_SPOT)
            .expect("a spot")
            .with_equity_vols(fixture::EQUITY, price_vols())
            .with_repo_curve(fixture::REPO_KEY, zero.clone())
            .with_security_spread(fixture::ISSUER, zero.clone());
        for name in [fixture::IDX, fixture::EUR3M, fixture::EUR6M] {
            market = market.with_projection(name, zero.clone());
        }
        for currency in [usd, eur] {
            market = market
                .with_discount(CollateralSpec::Currency(currency), zero.clone())
                .with_swaption_vols(currency, rate_vols())
                .with_cap_vols(currency, rate_vols())
                .with_pinned_input(hull_white_mean_reversion_label(currency), 0.03)
                .with_pinned_input(hull_white_sigma_label(currency), STILL);
        }
        for name in [fixture::ENTITY, fixture::BETA, fixture::GAMMA] {
            market = market.with_credit_curve(fixture::cid(name), alive.clone(), Some(0.4));
        }
        market
            .with_discount(CollateralSpec::Currency(ccy("GBP")), zero)
            .with_credit_curve(fixture::cid(fixture::CREDIT_INDEX), alive, Some(0.4))
            .with_base_correlation(
                fixture::CREDIT_INDEX.parse().expect("an index"),
                Arc::new(BaseCorrelation::new(&[(0.03, 0.3), (0.15, 0.5)]).expect("ordered")),
            )
            .with_credit_vols(
                fixture::cid(fixture::ENTITY),
                CreditVolSurface::flat(0.1).expect("flat"),
            )
            .with_credit_intensity(&fixture::cid(fixture::ENTITY), usd, 0.1, STILL, 0.0)
            .with_future_option_vols(fixture::future_contract(), price_vols())
            .with_future_price(fixture::future_contract(), 111.25)
            .expect("a price")
    }

    /// `product` with nothing of its own that moves its value, either.
    fn at_rest(mut product: AnyInstrument) -> AnyInstrument {
        match &mut product {
            // The event intensity is a term of the note, not of the market.
            AnyInstrument::CatastropheBond(b) => b.intensity = 0.0,
            AnyInstrument::BasketOption(o) => {
                for a in &mut o.assets {
                    a.volatility = 0.;
                    a.yield_rate = 0.;
                }
            }
            // Likewise this option's volatility.
            AnyInstrument::FloatFloatSwaption(o) => o.normal_vol = 0.0,
            // Both legs are compiled receive-oriented; the fixture's is not.
            AnyInstrument::CrossCurrency(s)
                if s.pay.coupons.direction() == crate::Direction::Pay =>
            {
                s.pay.coupons = s.pay.coupons.clone().flipped();
            }
            _ => {}
        }
        product
    }

    /// Windows a product cannot be valued at one end of, or in which its
    /// holder would have exercised early, which these payments exclude.
    fn is_out_of_scope(name: &str, from: Date, to: Date) -> bool {
        let crosses = |date| from < date && date <= to;
        match name {
            "CallableSwap" | "CallableMoneyMarket" => crosses(d(2028, 1, 1)),
            // Delivered.
            "BondFuturePosition" => to > d(2027, 3, 31),
            "RateFuture" => to > d(2026, 6, 17),
            // The first three read dates the curve has passed; the last two
            // are not priced without a volatility, or without a hazard.
            "CurvePin"
            | "NthToDefaultSwap"
            | "CdoTranche"
            | "LatticeConvertible"
            | "CreditDefaultSwapOption" => true,
            // A later reset starts from a price the market does not hold.
            "BondTotalReturnSwap" => from != d(2026, 1, 1) || to < d(2027, 1, 1),
            _ => false,
        }
    }

    /// The fixture's products, and the forms of them whose value is not their
    /// table: credit-tagged, capped, in the money, cash-settled, short.
    #[allow(clippy::too_many_lines, reason = "a list of fixtures")]
    fn products() -> Vec<(String, AnyInstrument)> {
        let (usd, eur) = (ccy("USD"), ccy("EUR"));
        let issuer = || Some(fixture::cid(fixture::ENTITY));
        let mut all: Vec<(String, AnyInstrument)> = fixture::families()
            .into_iter()
            // Marked by a rule of their own, not by what is left to be paid:
            // an open repo is re-dated every day, a securities loan's fee
            // accrues on the bond's changing value. Neither reads a table
            // here; the book settles both before asking.
            .filter(|(name, ..)| !matches!(*name, "OpenRepo" | "SecuritiesLoan"))
            .map(|(name, product, _)| (name.to_owned(), at_rest(product)))
            .collect();
        let mut add = |name: &str, product| all.push((name.to_owned(), product));

        let mut bond = fixture::callable();
        bond.issuer = issuer();
        add(
            "callable, tagged",
            AnyInstrument::Callable(Box::new(bond.clone())),
        );
        bond.schedule.clear();
        add("bullet, tagged", AnyInstrument::Callable(Box::new(bond)));
        let mut linker = fixture::linker();
        linker.issuer = issuer();
        add(
            "linker, tagged",
            AnyInstrument::InflationLinkedBond(Box::new(linker)),
        );
        let mut note = fixture::frn();
        note.issuer = issuer();
        add(
            "floater, tagged",
            AnyInstrument::FloatingRateNote(Box::new(note)),
        );
        // The coupon is the 25bp margin over a zero index.
        add(
            "floater, capped in the money",
            AnyInstrument::FloatingRateNote(Box::new(fixture::frn().with_cap(0.001))),
        );
        add(
            "floater, floored in the money",
            AnyInstrument::FloatingRateNote(Box::new(fixture::frn().with_floor(0.02))),
        );
        add(
            "bond forward, knocking out",
            AnyInstrument::BondForward(Box::new(
                fixture::bond_forward().with_knockout(fixture::cid(fixture::ENTITY)),
            )),
        );
        let mut floor = fixture::cap_floor();
        floor.kind = CapFloorKind::Floor;
        add(
            "floor, in the money",
            AnyInstrument::InterestRateCapFloor(Box::new(floor)),
        );
        let mut receiver = fixture::european_swaption();
        receiver.kind = Side::Receiver;
        add(
            "receiver swaption, in the money",
            AnyInstrument::EuropeanSwaption(Box::new(receiver)),
        );
        let mut short = fixture::asset_swap();
        short.position = crate::core::sides::Position::Short;
        add(
            "asset swap, sold",
            AnyInstrument::AssetSwap(Box::new(short)),
        );

        for (settle, code) in [(usd, "quote"), (eur, "base")] {
            let forward = fixture::fx_forward()
                .cash_settled(
                    FixingSource::Single("FX-EURUSD".into()),
                    d(2026, 12, 30),
                    settle,
                )
                .expect("settles in the pair");
            let forward = forward
                .with_collateral(CollateralSpec::Currency(eur), CollateralSpec::Currency(usd));
            add(
                &format!("forward, cash in {code}"),
                AnyInstrument::FxForward(forward),
            );
            let mut option = fixture::fx_option();
            option.strike = crate::Strike::Absolute(1.02);
            let option = option
                .cash_settled(
                    FixingSource::Single("FX-EURUSD".into()),
                    d(2026, 12, 30),
                    settle,
                )
                .expect("settles in the pair")
                .with_collateral(CollateralSpec::Currency(eur), CollateralSpec::Currency(usd));
            add(
                &format!("FX call, cash in {code}"),
                AnyInstrument::FxOption(option),
            );
        }
        for (name, kind, strike) in [
            ("in the money", OptionKind::Call, 1.02),
            ("in the money", OptionKind::Put, 1.15),
            ("out of the money", OptionKind::Put, 1.02),
        ] {
            let mut option = fixture::fx_option();
            (option.kind, option.strike) = (kind, crate::Strike::Absolute(strike));
            add(
                &format!("FX {kind:?}, {name}"),
                AnyInstrument::FxOption(option.clone()),
            );
            option.notional_base = -option.notional_base;
            add(
                &format!("FX {kind:?}, {name}, sold"),
                AnyInstrument::FxOption(option),
            );
        }
        for (name, payoff) in [
            ("digital", FxPayoff::Digital),
            (
                "quanto",
                FxPayoff::Quanto {
                    settlement: ccy("GBP"),
                    conversion: 0.8,
                    cross_vol: 0.0,
                    correlation: 0.0,
                },
            ),
        ] {
            let exotic =
                FxExotic::new(eur, usd, 1e6, OptionKind::Call, d(2027, 1, 1), 1.02, payoff)
                    .expect("well formed");
            add(name, AnyInstrument::FxExotic(Box::new(exotic)));
        }
        all
    }

    /// Why a product is refused over a window it settles in.
    fn refusal_is_stated(name: &str, error: &PricingError) -> bool {
        matches!(
            name,
            "EquityTotalReturnSwap"
                | "RepackNote"
                | "FloatFloatSwaption"
                | "BermudanSwaption"
                | "FxExotic"
        ) && error.to_string().contains("cash paid over a window")
            || error.to_string().contains("running past the expiry")
    }

    #[test]
    fn a_value_falls_by_what_the_position_is_paid() {
        let windows = [
            (d(2026, 1, 1), d(2026, 1, 2)),
            (d(2026, 1, 1), d(2026, 7, 6)),
            (d(2026, 1, 1), d(2027, 1, 1)),
            (d(2026, 7, 6), d(2027, 1, 7)),
            (d(2027, 1, 1), d(2027, 1, 5)),
            (d(2026, 7, 6), d(2028, 1, 3)),
            (d(2030, 6, 3), d(2031, 3, 3)),
        ];
        let still: std::collections::BTreeMap<Date, MarketContext> = windows
            .iter()
            .flat_map(|(from, to)| [*from, *to])
            .map(|date| (date, still(date)))
            .collect();
        let mut wrong = Vec::new();
        let (mut settled, mut refused) = (0, std::collections::BTreeSet::new());
        for (name, product) in products() {
            for (from, to) in windows {
                if is_out_of_scope(&name, from, to) {
                    continue;
                }
                let (before, after) = (&still[&from], &still[&to]);
                let book = Book::new().with(crate::Trade::new("T", product.clone(), 1.0));
                let (Ok(v0), Ok(v1)) = (book.npv_on(before), book.npv_on(after)) else {
                    wrong.push(format!(
                        "{name} {from}..{to}: unpriced {:?} {:?}",
                        book.npv_on(before).err().map(|e| e.to_string()),
                        book.npv_on(after).err().map(|e| e.to_string())
                    ));
                    continue;
                };
                for close in [None, Some(after)] {
                    match payments(&product, before, to, close) {
                        Err(e) if refusal_is_stated(&name, &e) => {
                            refused.insert(name.clone());
                        }
                        Err(e) => wrong.push(format!("{name} {from}..{to}: {e}")),
                        Ok(_) => {
                            let cash = book.cash_paid(before, to, close).expect("just read");
                            settled += usize::from(cash != 0.0);
                            if (cash + v1 - v0).abs() > 20.0 {
                                wrong.push(format!(
                                    "{name} {from}..{to} close={}: cash {cash:.2}, value {v0:.2} -> {v1:.2}, lost {:.2}",
                                    close.is_some(),
                                    cash + v1 - v0
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(settled > 150, "only {settled} windows paid anything");
        assert!(refused.len() >= 6, "{refused:?}");
    }

    /// A product that settles for an amount the markets do not say is
    /// refused over the window it settles in, and pays nothing before it.
    #[test]
    fn an_unknown_settlement_is_refused_only_in_its_own_window() {
        let before = still(d(2026, 1, 1));
        let mut seen = 0;
        for (name, product, _) in fixture::families() {
            let quiet = match name {
                "EquityTotalReturnSwap"
                | "BermudanSwaption"
                | "FloatFloatSwaption"
                | "CreditDefaultSwapOption"
                | "FxExotic" => d(2026, 1, 2),
                _ => continue,
            };
            seen += 1;
            assert_eq!(payments(&product, &before, quiet, None).expect(name), []);
            let error = payments(&product, &before, d(2035, 1, 1), None).expect_err(name);
            assert!(
                error.to_string().contains("cash paid over a window"),
                "{name}: {error}"
            );
        }
        assert_eq!(seen, 5);
    }

    /// Across an expiry the realised print decides the payoff, not the
    /// opening spot; with no print and no market of the day, it is refused.
    #[test]
    fn a_closing_print_settles_an_option_the_opening_market_only_forecasts() {
        let (from, to) = (d(2026, 12, 31), d(2027, 1, 7));
        let option = AnyInstrument::FxOption(fixture::fx_option());
        let before = still(from);
        let bare = MarketContext::new(to);
        let error = payments(&option, &before, to, Some(&bare)).expect_err("no print");
        assert!(error.to_string().contains("FX-EURUSD"), "{error}");
        let printed = bare.with_fixings(
            FixingStore::from_observations(&[("FX-EURUSD", d(2027, 1, 1), 1.25)]).expect("a print"),
        );
        let paid = payments(&option, &before, to, Some(&printed)).expect("settles");
        assert_eq!(paid.len(), 1);
        assert_eq!(paid[0].date, d(2027, 1, 5));
        assert!((paid[0].amount - 10_000_000.0 * (1.25 - 1.10)).abs() < 1e-3);
        // Struck above today's spot, the forecast is that it lapses.
        let forecast = payments(&option, &before, to, None).expect("forecast");
        assert_eq!(forecast.iter().map(|p| p.amount).sum::<f64>(), 0.0);
    }
}
