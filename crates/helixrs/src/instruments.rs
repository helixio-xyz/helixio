//! Instrument types: what a trade *is*, with no opinion on how it is valued.
//!
//! Every field is passive contract data, and no type here takes a scalar type
//! parameter — an instrument is the same value whatever mode it will later be
//! priced in. What a trade holds is its legs (themselves compiled and passive),
//! its currency, its collateral, and the identifiers naming the market data it
//! is priced against.
//!
//! The pricers live one layer up, with the seam they are written against,
//! because pricing needs the resolved market view, and the view is the seam's
//! business. An instrument that knew how to fetch its own curves would be a
//! layering inversion wearing a convenience.

pub mod asset_swap;
pub mod basket;
pub mod bond_derivatives;
pub mod bonds;
pub mod cap_floor;
pub mod contingent;
pub mod cpi_cap_floor;
pub mod credit;
pub mod credit_linked;
pub mod crypto_option;
pub mod curve_pin;
pub mod equity;
pub mod fee;
pub mod financing;
pub mod fx;
pub mod listed_option;
pub mod money_market;
pub mod mortgage;
pub mod option_package;
pub mod perpetual;
pub mod pik;
pub mod position;
pub mod rates;
pub mod repack;
pub mod repo;
pub mod spot;
pub mod straddle;
pub mod structured;
pub mod swaptions;
pub mod yoy_cap_floor;

use credit::{
    CdoTranche, CreditDefaultSwap, CreditDefaultSwapOption, CreditLinkedNote,
    IndexCreditDefaultSwap, NthToDefaultSwap,
};
use rates::{
    CrossCurrencySwap, ForwardRateAgreement, OvernightIndexedSwap, RateFuture, TenorBasisSwap,
    VanillaSwap, YoyInflationSwap, ZeroCouponInflationSwap, ZeroCouponSwap,
};

use asset_swap::AssetSwap;
use bond_derivatives::BondOption;
use pik::PaymentInKindBond;
use repack::RepackNote;
use swaptions::{BermudanSwaption, EuropeanSwaption};

/// What every built-in product states about itself, beside how it is priced.
///
/// Each product answers in its own module, next to its struct, so a new
/// product states these where it is defined rather than as a new arm in a match
/// here. [`AnyInstrument`] forwards through `dispatch!`.
pub trait Product {
    /// The currency the product pays in. An FX product values in its quote
    /// currency; a book converts.
    fn currency(&self) -> crate::statics::money::Currency;

    /// The legs the product **itself** holds, in a declared order, or `None`
    /// for a product that holds none — see [`AnyInstrument::legs`]. No
    /// default: every product states which it is.
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>>;

    /// The contract dates the product resolved to, as `(name, date)` pairs —
    /// exactly the dates its **stated** constructor takes, so a product built
    /// through a derived form can be read back and rebuilt through the stated
    /// one. Empty for a product with no stated form. No default: every
    /// product states which it is — see [`AnyInstrument::contract_dates`].
    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)>;

    /// The date of the product's final payment, where a calibration instrument can
    /// be built on it; `None` for a product no ladder is built from.
    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        None
    }

    /// This product re-struck at the par rate `rate` — the scalar a par
    /// calibration instrument on it is quoted in — or `None` for a product that
    /// carries no such scalar. What a quote scenario moves a calibration instrument to.
    fn restruck_at_rate(&self, _rate: f64) -> Option<AnyInstrument> {
        None
    }

    /// This product re-struck at the basis spread `spread` on its spread
    /// leg, or `None` for a product that quotes none.
    fn restruck_at_spread(&self, _spread: f64) -> Option<AnyInstrument> {
        None
    }

    /// An upper estimate of the nodes of the lattice, tree or finite pool the
    /// product is valued on from `as_of`; zero for a product that needs none.
    /// It decides how a book is shared out over threads and recordings, and
    /// never what the product is worth.
    fn model_nodes(&self, _as_of: jiff::civil::Date) -> usize {
        0
    }
}

/// A product-specific reading asked of another product: the verb, the
/// product it takes and the product it was given. A caller's input, raised as
/// `ValueError` in Python, carrying this text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotTheProduct {
    /// The verb asked.
    pub entry_point: &'static str,
    /// The product the verb takes.
    pub wanted: &'static str,
    /// The product it was given.
    pub product: &'static str,
}

impl std::fmt::Display for NotTheProduct {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} takes a {}, not a {}",
            self.entry_point, self.wanted, self.product
        )
    }
}

impl std::error::Error for NotTheProduct {}

impl From<NotTheProduct> for crate::market::context::PricingError {
    fn from(e: NotTheProduct) -> Self {
        crate::market::context::PricingError::UnsupportedForProduct {
            entry_point: e.entry_point,
            product: e.product,
        }
    }
}

/// A boxed product states what the product inside it states, so the boxed
/// variants forward like the rest.
impl<T: Product + ?Sized> Product for Box<T> {
    fn currency(&self) -> crate::statics::money::Currency {
        (**self).currency()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        (**self).legs()
    }
    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        (**self).contract_dates()
    }
    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        (**self).final_payment_date()
    }
    fn restruck_at_rate(&self, rate: f64) -> Option<AnyInstrument> {
        (**self).restruck_at_rate(rate)
    }
    fn restruck_at_spread(&self, spread: f64) -> Option<AnyInstrument> {
        (**self).restruck_at_spread(spread)
    }
    fn model_nodes(&self, as_of: jiff::civil::Date) -> usize {
        (**self).model_nodes(as_of)
    }
}

/// An upper estimate of the nodes of a short-rate lattice from `as_of` to
/// `horizon`.
///
/// A Hull-White lattice widens by one node a side per step until its mean
/// reversion holds it, so `n` steps are at most `n²` nodes.
pub(crate) fn lattice_nodes(as_of: jiff::civil::Date, horizon: jiff::civil::Date) -> usize {
    let days = crate::dates::ordinal(horizon) - crate::dates::ordinal(as_of);
    let days = usize::try_from(days).unwrap_or(0);
    (days * crate::models::lattice::DEFAULT_STEPS_PER_YEAR as usize)
        .div_ceil(365)
        .pow(2)
}

/// The last payment date across `legs`' coupons — a swap's final payment.
pub(crate) fn last_payment(legs: &[&crate::cashflows::legs::Leg]) -> Option<jiff::civil::Date> {
    use crate::cashflows::coupons::AnyCoupon;
    legs.iter()
        .flat_map(|leg| leg.coupons().iter().map(AnyCoupon::payment_date))
        .max()
}

/// Declares the built-in products once. From one list it derives the enum, the
/// runtime name [`AnyInstrument::product_name`] returns, the
/// [`AnyInstrument::PRODUCT_NAMES`] a caller resolves against, and `dispatch!`,
/// which writes the forwarding match every per-product method delegates
/// through.
///
/// Hand-kept statements of the same list are how the list drifts: a product
/// priceable but unnameable, and four pricer matches per product that say
/// nothing but "ask the product". Generated from
/// one list, a new built-in product is a line here, its own impls, and its
/// binding. The leading `$` is passed in so the generated `dispatch!` can have
/// metavariables of its own on stable Rust.
/// The two standard conversions into [`AnyInstrument`] for one arm: from the
/// product and from a box of it. Whether the arm stores the product boxed is
/// decided here, so a caller writes `product.into()` either way.
macro_rules! product_conversions {
    ($variant:ident, Box<$inner:ty>) => {
        impl From<$inner> for AnyInstrument {
            fn from(product: $inner) -> Self {
                AnyInstrument::$variant(Box::new(product))
            }
        }

        impl From<Box<$inner>> for AnyInstrument {
            fn from(product: Box<$inner>) -> Self {
                AnyInstrument::$variant(product)
            }
        }

        #[cfg(test)]
        impl BothConversions for Box<$inner> {
            fn both_conversions(self) -> [AnyInstrument; 2] {
                [
                    AnyInstrument::from(self.clone()),
                    AnyInstrument::from(*self),
                ]
            }
        }
    };
    ($variant:ident, $inner:ty) => {
        impl From<$inner> for AnyInstrument {
            fn from(product: $inner) -> Self {
                AnyInstrument::$variant(product)
            }
        }

        impl From<Box<$inner>> for AnyInstrument {
            fn from(product: Box<$inner>) -> Self {
                AnyInstrument::$variant(*product)
            }
        }

        #[cfg(test)]
        impl BothConversions for $inner {
            fn both_conversions(self) -> [AnyInstrument; 2] {
                [
                    AnyInstrument::from(self.clone()),
                    AnyInstrument::from(Box::new(self)),
                ]
            }
        }
    };
}

/// What an arm stores, converted back into [`AnyInstrument`] both ways: from
/// the product and from a box of it. For the test that every product has
/// both conversions and each lands on its own arm.
#[cfg(test)]
pub(crate) trait BothConversions {
    fn both_conversions(self) -> [AnyInstrument; 2];
}

macro_rules! products {
    ($d:tt $( $(#[$doc:meta])* $variant:ident($($ty:tt)+) => $name:literal, )+) => {
        /// The closed instrument set.
        ///
        /// Closed for the usual reason — the pricers dispatch on it generically and a
        /// new product should be a variant the compiler makes every caller handle — and
        /// with one rule: **no arm panics.** An arm that cannot answer an entry point
        /// returns a typed error naming itself.
        #[derive(Clone, Debug, PartialEq)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        #[non_exhaustive]
        pub enum AnyInstrument {
            $( $(#[$doc])* $variant($($ty)+), )+
        }

        $( product_conversions!($variant, $($ty)+); )+

        #[cfg(test)]
        impl AnyInstrument {
            /// This instrument taken out of its arm and converted back, from
            /// the product and from a box of it.
            pub(crate) fn both_conversions(self) -> [AnyInstrument; 2] {
                match self {
                    $( AnyInstrument::$variant(product) => BothConversions::both_conversions(product), )+
                }
            }
        }

        impl AnyInstrument {
            /// Every product name [`product_name`](Self::product_name) can
            /// return, in declaration order — what a caller resolving a name at
            /// runtime matches against.
            pub const PRODUCT_NAMES: [&'static str; [$($name),+].len()] = [$($name),+];

            /// A short name for the arm, for error messages that have to name a
            /// product.
            #[must_use]
            pub fn product_name(&self) -> &'static str {
                match self {
                    $( AnyInstrument::$variant(_) => $name, )+
                }
            }

            /// Which product this is: the arm, without what it carries.
            #[must_use]
            pub fn product_kind(&self) -> ProductKind {
                match self {
                    $( AnyInstrument::$variant(_) => ProductKind::$variant, )+
                }
            }
        }

        /// The closed product set as a vocabulary: one member per arm of
        /// [`AnyInstrument`], coded by the name
        /// [`product_name`](AnyInstrument::product_name) returns. Generated
        /// from the same list, so the two cannot drift.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum ProductKind {
            $( $(#[$doc])* $variant, )+
        }

        crate::core::vocabulary::impl_vocabulary! {
            ProductKind, "product";
            $( $variant => $name; )+
        }

        /// `dispatch!(on, x => body)`: `body` evaluated with `x` bound to the
        /// product inside `on`, whichever it is — the forwarding match, written
        /// once for every per-product method.
        macro_rules! dispatch {
            ($d on:expr, $d bind:ident => $d body:expr) => {
                match $d on {
                    $( AnyInstrument::$variant($d bind) => $d body, )+
                }
            };
        }
        pub(crate) use dispatch;
    };
}

products! { $
    /// A vanilla fixed-versus-IBOR swap.
    Vanilla(VanillaSwap) => "VanillaSwap",
    /// An overnight-indexed swap.
    Ois(OvernightIndexedSwap) => "OvernightIndexedSwap",
    /// A single-name credit default swap.
    Cds(CreditDefaultSwap) => "CreditDefaultSwap",
    /// A callable (or puttable) fixed-rate bond, priced on the short-rate
    /// lattice; with an empty schedule, the bullet bond itself.
    Callable(Box<bonds::CallableBond>) => "CallableBond",
    /// An outright FX forward, physically or cash settled.
    FxForward(fx::FxForward) => "FxForward",
    /// A curve's own reading at a date, as a calibration target.
    CurvePin(curve_pin::CurvePin) => "CurvePin",
    /// A strip of caplets or floorlets on a term index.
    InterestRateCapFloor(Box<cap_floor::InterestRateCapFloor>) => "InterestRateCapFloor",
    /// A CMS leg — a swap index's convexity-adjusted rate each period —
    /// against another leg.
    CmsSwap(Box<crate::market::cms::CmsSwap>) => "CmsSwap",
    /// An FX swap: a near and a far forward in opposite directions.
    FxSwap(fx::FxSwap) => "FxSwap",
    /// A European FX vanilla, priced by Garman-Kohlhagen off the pair's surface.
    FxOption(fx::FxOption) => "FxOption",
    /// A bond forward: the reference bond carried on its repo curve against a
    /// locked strike.
    BondForward(Box<financing::BondForward>) => "BondForward",
    /// A position in a bond future: a resolved deliverable basket, margined
    /// daily, valued off the cheapest to deliver's forward.
    BondFuturePosition(Box<bond_derivatives::BondFuturePosition>) => "BondFuturePosition",
    /// A bond total return swap: the bond's total return against a funding
    /// leg, carried on its repo curve.
    BondTotalReturnSwap(Box<financing::BondTotalReturnSwap>) => "BondTotalReturnSwap",
    /// A repo, reverse repo or buy/sell-back: cash against a bond, its cash
    /// leg valued on the repo curve the collateral finances on.
    Repo(Box<repo::Repo>) => "Repo",
    /// An open repo: no far date, valued each day as the repo ending on the
    /// next business day.
    OpenRepo(Box<repo::OpenRepo>) => "OpenRepo",
    /// A securities loan: a bond lent for a fee on its value, against cash
    /// at a rebate or against other securities.
    SecuritiesLoan(Box<repo::SecuritiesLoan>) => "SecuritiesLoan",
    /// A tri-party repo: cash against a basket an agent allocates.
    TriPartyRepo(Box<repo::TriPartyRepo>) => "TriPartyRepo",
    /// A cross-currency asset swap: a bond packaged with a floating leg in
    /// another currency at a contract FX rate.
    CrossCurrencyAssetSwap(Box<asset_swap::CrossCurrencyAssetSwap>) => "CrossCurrencyAssetSwap",
    /// A forward-rate agreement.
    Fra(ForwardRateAgreement) => "ForwardRateAgreement",
    /// A zero-coupon bond: one face payment, quoted on a discount basis.
    ZeroCouponBond(Box<bonds::zero_coupon::ZeroCouponBond>) => "ZeroCouponBond",
    /// A STIR futures position.
    RateFuture(RateFuture) => "RateFuture",
    /// A zero-coupon swap.
    Zcs(Box<ZeroCouponSwap>) => "ZeroCouponSwap",
    /// A zero-coupon inflation swap: one payment each side at maturity.
    ZeroCouponInflationSwap(Box<ZeroCouponInflationSwap>) => "ZeroCouponInflationSwap",
    /// A year-on-year inflation swap: a strip of annual index ratios.
    YoyInflationSwap(Box<YoyInflationSwap>) => "YoyInflationSwap",
    /// A single-currency tenor basis swap.
    TenorBasis(Box<TenorBasisSwap>) => "TenorBasisSwap",
    /// A cross-currency swap, valued in its pay currency.
    CrossCurrency(Box<CrossCurrencySwap>) => "CrossCurrencySwap",
    /// A floating-rate note.
    FloatingRateNote(Box<bonds::FloatingRateNote>) => "FloatingRateNote",
    /// An inflation-linked bond.
    InflationLinkedBond(Box<bonds::InflationLinkedBond>) => "InflationLinkedBond",
    /// An index CDS on its index curve, scaled by the index factor.
    IndexCds(Box<IndexCreditDefaultSwap>) => "IndexCreditDefaultSwap",
    /// A credit-linked note.
    CreditLinkedNote(Box<CreditLinkedNote>) => "CreditLinkedNote",
    /// A credit-linked swap: legs tagged independent, contingent, default or
    /// recovery against one reference entity, in one currency or several.
    CreditLinkedSwap(Box<credit_linked::CreditLinkedSwap>) => "CreditLinkedSwap",
    /// A European option on a CDS, off the name's credit vol surface.
    CdsOption(Box<CreditDefaultSwapOption>) => "CreditDefaultSwapOption",
    /// A synthetic CDO tranche under base correlation.
    CdoTranche(Box<CdoTranche>) => "CdoTranche",
    /// An nth-to-default basket swap.
    NthToDefault(Box<NthToDefaultSwap>) => "NthToDefaultSwap",
    /// A European swaption, off the surface or under Hull-White.
    EuropeanSwaption(Box<EuropeanSwaption>) => "EuropeanSwaption",
    /// A Bermudan swaption on the Hull-White lattice.
    BermudanSwaption(Box<BermudanSwaption>) => "BermudanSwaption",
    /// A European option on a cash bond, off the yield vol surface or under
    /// Hull-White.
    BondOption(Box<BondOption>) => "BondOption",
    /// A fixed-rate payment-in-kind bond: one accreted redemption at maturity.
    PaymentInKindBond(Box<PaymentInKindBond>) => "PaymentInKindBond",
    /// An asset swap: a bullet bond packaged with a floating spread leg.
    AssetSwap(Box<AssetSwap>) => "AssetSwap",
    /// A note paying a leg of composed coupons and redeeming its face.
    StructuredNote(Box<structured::StructuredNote>) => "StructuredNote",
    /// A strip of year-on-year inflation caplets or floorlets.
    YoyInflationCapFloor(Box<yoy_cap_floor::YoyInflationCapFloor>) => "YoyInflationCapFloor",
    /// A zero-coupon inflation cap or floor: one option on an index ratio.
    ZeroCouponInflationCapFloor(Box<cpi_cap_floor::ZeroCouponInflationCapFloor>) => "ZeroCouponInflationCapFloor",
    /// An option on a listed bond future, off the quoted futures price and
    /// the contract's option vol surface.
    BondFutureOption(Box<bond_derivatives::BondFutureOption>) => "BondFutureOption",
    /// A single-asset repack note: an SPV's asset swap on a credit-risky bond,
    /// booked from the bank's or the noteholders' side, with its gap.
    RepackNote(Box<RepackNote>) => "RepackNote",
    /// A swap cancellable on Bermudan dates by its holder or the counterparty.
    CallableSwap(Box<swaptions::CallableSwap>) => "CallableSwap",
    /// A quantity of one equity's total return against a funding leg.
    EquityTotalReturnSwap(Box<financing::EquityTotalReturnSwap>) => "EquityTotalReturnSwap",
    /// A European option on a quoted equity.
    EquityOption(Box<equity::EquityOption>) => "EquityOption",
    /// A standalone fee: one known amount on a date.
    Fee(Box<fee::Fee>) => "Fee",
    /// A money-market deposit or loan: the principal placed, the interest
    /// on each period and the repayment.
    MoneyMarket(Box<money_market::MoneyMarket>) => "MoneyMarket",
    /// A money-market deposit or loan valued on its borrower's or taker's
    /// credit.
    CreditLinkedMoneyMarket(Box<money_market::CreditLinkedMoneyMarket>) => "CreditLinkedMoneyMarket",
    /// A money-market deposit or loan the borrower may prepay or the lender
    /// demand back, on the Hull-White lattice.
    CallableMoneyMarket(Box<money_market::CallableMoneyMarket>) => "CallableMoneyMarket",
    /// Two options of one strategy, quoted on one flat vol.
    Straddle(Box<straddle::Straddle>) => "Straddle",
    /// A monthly fixed-rate mortgage pass-through.
    MortgagePool(Box<mortgage::MortgagePool>) => "MortgagePool",
    /// European option on a tenor basis swap.
    FloatFloatSwaption(Box<contingent::FloatFloatSwaption>) => "FloatFloatSwaption",
    /// Fixed-rate bond convertible at maturity.
    ConvertibleBond(Box<contingent::ConvertibleBond>) => "ConvertibleBond",
    /// First-event loss note.
    CatastropheBond(Box<contingent::CatastropheBond>) => "CatastropheBond",
    /// A single-name CDS with explicit valuation settings.
    ConfiguredCds(Box<credit::ConfiguredCds>) => "ConfiguredCds",
    /// European digital, geometric Asian or quanto FX payoff.
    FxExotic(Box<fx::FxExotic>) => "FxExotic",
    /// Credit-sensitive convertible with optional early exercise.
    LatticeConvertible(Box<contingent::LatticeConvertible>) => "LatticeConvertible",
    /// A European option on jointly observed prices.
    BasketOption(Box<basket::BasketOption>) => "BasketOption",
}

impl AnyInstrument {
    /// Central difference of settled PV for two symmetrically shocked markets.
    /// The result is per unit of the input whose half-width is `step`.
    ///
    /// # Errors
    /// Requires a positive finite half-width and two priceable markets.
    pub fn settlement_delta(
        &self,
        down: &crate::MarketContext,
        up: &crate::MarketContext,
        step: f64,
    ) -> Result<f64, crate::PricingError> {
        if !step.is_finite() || step <= 0.0 {
            return Err(crate::PricingError::MalformedDeclaration {
                product: self.product_name(),
                detail: "settlement_delta requires a positive finite step".into(),
            });
        }
        Ok((self.npv(up)? - self.npv(down)?) / (2.0 * step))
    }
}

impl AnyInstrument {
    /// The risk axes this instrument's value can move on, read off the
    /// [risk factors](crate::market::context::PricingRiskFactors) it declares
    /// to be priced.
    ///
    /// # Errors
    /// [`PricingError`](crate::market::context::PricingError) where the
    /// instrument cannot state its factors.
    pub fn axes(
        &self,
    ) -> Result<crate::market::risk::AxisSet, crate::market::context::PricingError> {
        use crate::market::context::PricingRiskFactors;
        Ok(self.risk_factors()?.axes())
    }

    /// The one flat volatility under which this option or straddle is worth
    /// `premium` — or, with none given, its own value — on `market`: a book of
    /// this one trade, read by [`Book::implied_vol_on`](crate::Book::implied_vol_on).
    ///
    /// # Errors
    /// As [`Book::implied_vol_on`](crate::Book::implied_vol_on).
    pub fn implied_vol(
        &self,
        market: &crate::MarketContext,
        premium: Option<f64>,
    ) -> Result<f64, crate::market::context::PricingError> {
        if matches!(self,Self::EquityOption(o) if o.barrier.is_some()) {
            return self.barrier_implied_vol(market, premium, 1e-7, 4., 1e-8, 100);
        }
        crate::Book::new()
            .with(crate::Trade::new("instrument", self.clone(), 1.0))
            .implied_vol_on(market, premium)
    }

    /// The currency the instrument pays in.
    #[must_use]
    pub fn currency(&self) -> crate::statics::money::Currency {
        crate::instruments::dispatch!(self, product => Product::currency(product))
    }

    /// The date of the instrument's final payment — the pillar a calibration
    /// calibration instrument on it belongs to — where the product has one: the last coupon of
    /// a swap's legs, a FRA's or future's accrual end, a deposit's or a
    /// zero-coupon swap's maturity. `None` for products no ladder is built
    /// from.
    #[must_use]
    pub fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        crate::instruments::dispatch!(self, product => Product::final_payment_date(product))
    }

    /// The date the instrument starts accruing — what a recipe binder compares
    /// with spot and with the last pillar an earlier segment kept: a deposit's
    /// start, a future's or FRA's accrual start, an FX swap's near value date,
    /// and otherwise the earliest accrual start of its legs' coupons. `None`
    /// for a product with neither.
    #[must_use]
    pub fn accrual_start(&self) -> Option<jiff::civil::Date> {
        match self {
            AnyInstrument::MoneyMarket(m) => Some(m.start()),
            AnyInstrument::RateFuture(f) => Some(f.accrual_start),
            AnyInstrument::Fra(f) => Some(f.accrual_start),
            AnyInstrument::FxSwap(s) => Some(s.near().value_date),
            other => other
                .legs()?
                .iter()
                .flat_map(|leg| leg.coupons())
                .filter_map(crate::cashflows::coupons::AnyCoupon::accrual_start)
                .min(),
        }
    }

    /// The latest date the instrument reads: the latest of its legs' payment
    /// dates and of its IBOR coupons' fixing-window ends. On indexed
    /// coupons the last fixing's window can end past the final payment.
    /// `None` for a product with no legs.
    #[must_use]
    pub fn latest_relevant_date(&self) -> Option<jiff::civil::Date> {
        use crate::cashflows::coupons::AnyCoupon;
        let legs = self.legs()?;
        legs.iter()
            .flat_map(|leg| leg.coupons())
            .map(|coupon| match coupon {
                AnyCoupon::Ibor(c) => c
                    .fixing_window
                    .map_or(c.payment_date, |w| w.end.max(c.payment_date)),
                other => other.payment_date(),
            })
            .max()
    }

    /// The instrument re-struck at the par rate `rate`, where it carries one
    /// — see [`Product::restruck_at_rate`].
    #[must_use]
    pub fn restruck_at_rate(&self, rate: f64) -> Option<AnyInstrument> {
        crate::instruments::dispatch!(self, product => Product::restruck_at_rate(product, rate))
    }

    /// The instrument re-struck at the basis spread `spread`, where it quotes
    /// one — see [`Product::restruck_at_spread`].
    #[must_use]
    pub fn restruck_at_spread(&self, spread: f64) -> Option<AnyInstrument> {
        crate::instruments::dispatch!(self, product => Product::restruck_at_spread(product, spread))
    }

    /// The nodes of the model the product is valued on, as it estimates them.
    pub(crate) fn model_nodes(&self, as_of: jiff::civil::Date) -> usize {
        crate::instruments::dispatch!(self, product => Product::model_nodes(product, as_of))
    }
}

impl AnyInstrument {
    /// The legs this instrument **itself** holds, in a declared order, or
    /// `None` for a product that holds none.
    ///
    /// The distinction `None` draws is between a product with no coupon
    /// schedule and a schedule that happens to be empty. A matured bond has a
    /// leg whose future coupons are gone; a European FX option has no leg at
    /// all, and the two must not report the same thing.
    ///
    /// **Legs reachable through an embedded product are not returned.** A
    /// bond option holds a bond, an index CDS holds a single-name CDS, a bond
    /// forward holds the bond it is struck on — and in none of those cases are
    /// the embedded product's coupons the outer instrument's own payments.
    /// Returning them would present a CDS's premium schedule as a CDO
    /// tranche's cashflows.
    ///
    /// Note that most bonds hold no compiled leg to return: `FixedRateBond`
    /// carries a raw `schedule`, a coupon and a frequency, and materialises
    /// its flows when priced. Only the floating-rate note holds a `Leg`.
    ///
    /// Each product states its own in its [`Product`] impl, where `legs` has
    /// no default, so a new product cannot be added without stating which it
    /// is.
    #[must_use]
    pub fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        crate::instruments::dispatch!(self, product => Product::legs(product))
    }

    /// The contract dates this instrument resolved to, as `(name, date)` pairs.
    ///
    /// These are exactly the dates a **stated** constructor takes, so a product
    /// built through the derived form can be read back and rebuilt through the
    /// stated one — which is what makes the two forms checkable against each
    /// other rather than merely both present. A FRA lists `accrual_start`,
    /// `accrual_end` and `fixing_date`; a rate future `accrual_start` and
    /// `accrual_end`; a zero-coupon swap and a CDS `effective` and `maturity`;
    /// a deposit `start` and `maturity`; a vanilla or overnight swap built from
    /// dates `effective` and `termination`, the unadjusted dates its schedule
    /// was generated from.
    ///
    /// Empty for a product with no stated form — a swap assembled from legs
    /// among them: the listing names what a caller could state, not every date
    /// a product holds. `final_payment_date` remains the accessor for a
    /// calibration pillar. Each product states its own in its [`Product`]
    /// impl, where `contract_dates` has no default.
    #[must_use]
    pub fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        crate::instruments::dispatch!(self, product => Product::contract_dates(product))
    }

    /// This rate future with its convexity modelled under Hull-White, as
    /// [`RateFuture::with_hull_white_convexity`](crate::instruments::rates::RateFuture::with_hull_white_convexity);
    /// any other product is refused by name.
    ///
    /// # Errors
    ///
    /// [`NotTheProduct`] for any product other than a rate future.
    pub fn with_hull_white_convexity(self) -> Result<Self, NotTheProduct> {
        match self {
            AnyInstrument::RateFuture(f) => {
                Ok(AnyInstrument::RateFuture(f.with_hull_white_convexity()))
            }
            other => Err(other.refused("with_hull_white_convexity", "RateFuture")),
        }
    }
    /// The typed refusal a product-specific reading returns for another
    /// product: the verb, the product it takes and the product it was given.
    fn refused(&self, entry_point: &'static str, wanted: &'static str) -> NotTheProduct {
        NotTheProduct {
            entry_point,
            wanted,
            product: self.product_name(),
        }
    }

    /// The callable bond inside, or the refusal naming `entry_point`.
    pub(crate) fn callable(
        &self,
        entry_point: &'static str,
    ) -> Result<&bonds::CallableBond, NotTheProduct> {
        match self {
            AnyInstrument::Callable(b) => Ok(b),
            _ => Err(self.refused(entry_point, "CallableBond")),
        }
    }

    /// The floating-rate note inside, or the refusal naming `entry_point`.
    pub(crate) fn floating_rate_note(
        &self,
        entry_point: &'static str,
    ) -> Result<&bonds::FloatingRateNote, NotTheProduct> {
        match self {
            AnyInstrument::FloatingRateNote(n) => Ok(n),
            _ => Err(self.refused(entry_point, "FloatingRateNote")),
        }
    }

    /// The structured note inside, or the refusal naming `entry_point`.
    pub(crate) fn structured_note(
        &self,
        entry_point: &'static str,
    ) -> Result<&structured::StructuredNote, NotTheProduct> {
        match self {
            AnyInstrument::StructuredNote(n) => Ok(n),
            _ => Err(self.refused(entry_point, "StructuredNote")),
        }
    }

    /// The bond total return swap inside, or the refusal naming `entry_point`.
    pub(crate) fn bond_total_return_swap(
        &self,
        entry_point: &'static str,
    ) -> Result<&financing::BondTotalReturnSwap, NotTheProduct> {
        match self {
            AnyInstrument::BondTotalReturnSwap(s) => Ok(s),
            _ => Err(self.refused(entry_point, "BondTotalReturnSwap")),
        }
    }

    /// The repo inside, or the refusal naming `entry_point`.
    pub(crate) fn repo(&self, entry_point: &'static str) -> Result<&repo::Repo, NotTheProduct> {
        match self {
            AnyInstrument::Repo(r) => Ok(r),
            _ => Err(self.refused(entry_point, "Repo")),
        }
    }

    /// The payment-in-kind bond inside, or the refusal naming `entry_point`.
    pub(crate) fn payment_in_kind(
        &self,
        entry_point: &'static str,
    ) -> Result<&PaymentInKindBond, NotTheProduct> {
        match self {
            AnyInstrument::PaymentInKindBond(b) => Ok(b),
            _ => Err(self.refused(entry_point, "PaymentInKindBond")),
        }
    }

    /// The bond option inside, or the refusal naming `entry_point`.
    pub(crate) fn bond_option(
        &self,
        entry_point: &'static str,
    ) -> Result<&BondOption, NotTheProduct> {
        match self {
            AnyInstrument::BondOption(o) => Ok(o),
            _ => Err(self.refused(entry_point, "BondOption")),
        }
    }

    /// The bond future option inside, or the refusal naming `entry_point`.
    pub(crate) fn bond_future_option(
        &self,
        entry_point: &'static str,
    ) -> Result<&bond_derivatives::BondFutureOption, NotTheProduct> {
        match self {
            AnyInstrument::BondFutureOption(o) => Ok(o),
            _ => Err(self.refused(entry_point, "BondFutureOption")),
        }
    }

    /// The zero inside, or the refusal naming `entry_point`.
    pub(crate) fn zero_coupon_bond(
        &self,
        entry_point: &'static str,
    ) -> Result<&bonds::zero_coupon::ZeroCouponBond, NotTheProduct> {
        match self {
            AnyInstrument::ZeroCouponBond(b) => Ok(b),
            _ => Err(self.refused(entry_point, "ZeroCouponBond")),
        }
    }
}

#[cfg(test)]
mod dispatch_guard {
    //! A match over the product set belongs to the generated `dispatch!`, and
    //! a per-product fact to the product's own impl. A wide hand-kept match
    //! is a forwarding match kept by hand, and this guard refuses one.

    use std::path::Path;

    /// Arms naming a product that a match may carry before it is a match
    /// over the product set rather than over a few products it treats alike.
    const WIDE: usize = 6;

    /// The 1-based line of every match in `src` with at least [`WIDE`] arms
    /// naming an `AnyInstrument` variant.
    fn wide_matches(src: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(rel) = src[from..].find("match ") {
            let at = from + rel;
            from = at + "match ".len();
            let Some(open_rel) = src[at..].find('{') else {
                break;
            };
            let open = at + open_rel;
            if src[at..open].contains('\n') {
                continue;
            }
            let bytes = src.as_bytes();
            let (mut depth, mut end) = (0i32, open);
            while end < bytes.len() {
                match bytes[end] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                end += 1;
            }
            let arms = src[open..end]
                .lines()
                .filter(|l| {
                    l.trim_start()
                        .trim_start_matches('|')
                        .trim_start()
                        .starts_with("AnyInstrument::")
                })
                .count();
            if arms >= WIDE {
                out.push(src[..at].matches('\n').count() + 1);
            }
        }
        out
    }

    fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a readable source directory") {
            let path = entry.expect("a readable entry").path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn no_hand_kept_match_spans_the_product_set() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&src, &mut files);
        assert!(files.len() > 50, "the walk read only {} files", files.len());
        let wide: Vec<String> = files
            .iter()
            .flat_map(|f| {
                let text = std::fs::read_to_string(f).expect("readable");
                wide_matches(&text)
                    .into_iter()
                    .map(move |line| format!("{}:{line}", f.display()))
            })
            .collect();
        assert!(
            wide.is_empty(),
            "a match spans the product set by hand — forward it through \
             `dispatch!` or move the fact into each product's `Product` impl: {wide:?}"
        );
    }

    /// The guard fails on the shape it exists to stop.
    #[test]
    fn the_guard_sees_a_forwarding_match() {
        let arms = [
            "Vanilla",
            "Ois",
            "Cds",
            "Fra",
            "MoneyMarket",
            "ZeroCouponBond",
        ]
        .iter()
        .fold(String::new(), |mut acc, v| {
            use std::fmt::Write;
            let _ = writeln!(acc, "        AnyInstrument::{v}(p) => p.npv(view),");
            acc
        });
        let fixture = format!("fn f() {{\n    match self {{\n{arms}    }}\n}}\n");
        assert_eq!(wide_matches(&fixture), vec![2]);
        let narrow = "fn f() {\n    match self {\n        AnyInstrument::Cds(c) => 1,\n        _ => 0,\n    }\n}\n";
        assert!(wide_matches(narrow).is_empty());
    }
}
