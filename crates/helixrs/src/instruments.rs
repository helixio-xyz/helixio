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

// Keep one line per module, and only lists in this file: Git merges it line by
// line (`.gitattributes`). Code goes in `any_instrument`.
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

#[macro_use]
mod any_instrument;

#[cfg(test)]
use any_instrument::BothConversions;
pub use any_instrument::{NotTheProduct, Product};
pub(crate) use any_instrument::{last_payment, lattice_nodes};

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
