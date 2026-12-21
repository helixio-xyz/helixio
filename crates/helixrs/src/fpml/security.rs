//! Products on a security: a `bondOption`, a term or open `repo`, a European
//! or American `equityOption`, and a `returnSwap` on a share or listed index.
//!
//! A bond comes from the caller's security master, never from the terms a
//! document restates: the bond's `instrumentId`s are looked up in turn, and a
//! stated coupon or maturity that disagrees with the master's is refused. A
//! document states a coupon as a decimal (`0.014`) or in percent (`7.875`);
//! either agrees with a master coupon it equals in its own unit.

use super::Read;
use super::document::{El, FpmlError, built, unsupported};
use super::swaption::{adjusted, premiums};
use super::trade::{Component, Context, payment};
use crate::instruments::AnyInstrument;
use crate::instruments::bond_derivatives::{BondOption, BondStrike};
use crate::instruments::bonds::{CallableBond, FixedRateBond};
use crate::instruments::equity::EquityOption;
use crate::instruments::repo::{Repo, RepoRate, RepoSide, RepoTerms};
use crate::models::analytic::OptionKind;
use crate::statics::money::Currency;
use crate::statics::securities::PriceBasis;

/// The master's bond for a `bond` element, its restated terms checked.
pub(crate) fn bond(el: El<'_, '_>, ctx: &Context<'_>) -> Result<FixedRateBond, FpmlError> {
    let ids: Vec<&str> = el.children("instrumentId").map(El::text).collect();
    let missing = || FpmlError::Reference {
        kind: super::document::ReferenceKind::Security,
        key: ids.join(", "),
    };
    let master = ctx.securities.ok_or_else(missing)?;
    let stat = ids
        .iter()
        .find_map(|id| master.resolve(id))
        .ok_or_else(missing)?;
    if let Some(coupon) = el.child("couponRate") {
        let stated = coupon.decimal()?;
        let agrees = (stated - stat.coupon_rate).abs() < 1e-9
            || (stated / 100.0 - stat.coupon_rate).abs() < 1e-9;
        if !agrees {
            return Err(FpmlError::Disagrees {
                field: "couponRate".to_string(),
                stated: stated.to_string(),
                master: stat.coupon_rate.to_string(),
            });
        }
    }
    if let Some(maturity) = el.child("maturity") {
        let stated = maturity.date()?;
        if stated != stat.maturity {
            return Err(FpmlError::Disagrees {
                field: "maturity".to_string(),
                stated: stated.to_string(),
                master: stat.maturity.to_string(),
            });
        }
    }
    FixedRateBond::from_static(&stat).map_err(built)
}

/// The product's own `bond` element. A `convertibleBond` is refused by name,
/// and a product stating neither is a missing `bond`.
fn product_bond<'a, 'd>(product: El<'a, 'd>) -> Result<El<'a, 'd>, FpmlError> {
    if product.has("convertibleBond") {
        return Err(unsupported(format!("{}/convertibleBond", product.name())));
    }
    product.req("bond")
}

fn product_read<'a, 'd>(components: Vec<Component>) -> Read<'a, 'd> {
    Read {
        components,
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    }
}

fn with_premiums(
    mut components: Vec<Component>,
    option: El<'_, '_>,
    ctx: &Context<'_>,
    name: &str,
) -> Result<Vec<Component>, FpmlError> {
    let fees: Vec<AnyInstrument> = if name == "premium" {
        premiums(option, ctx)?
    } else {
        option
            .children(name)
            .map(|p| payment(p, ctx))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect()
    };
    for (n, fee) in fees.into_iter().enumerate() {
        components.push(Component {
            suffix: format!("/premium/{}", n + 1),
            instrument: fee,
            quantity: 1.0,
        });
    }
    Ok(components)
}

/// Reads a `bondOption`: a European option on the master's bond at the
/// stated strike price, its quantity the stated notional over the bond's
/// face, its premium a fee.
pub(crate) fn read_bond_option<'a, 'd>(
    option: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    option.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "buyerPartyReference",
            "sellerPartyReference",
            "optionType",
            "premium",
            "europeanExercise",
            "americanExercise",
            "bermudaExercise",
            "exerciseProcedure",
            "notionalAmount",
            "optionEntitlement",
            "entitlementCurrency",
            "numberOfOptions",
            "settlementType",
            "settlementDate",
            "strike",
            "bond",
            "convertibleBond",
        ],
        None,
    )?;
    for style in ["americanExercise", "bermudaExercise"] {
        if option.has(style) {
            return Err(unsupported(format!("bondOption/{style}")));
        }
    }
    let underlying = bond(product_bond(option)?, ctx)?;
    let face = underlying.face;
    let expiry = adjusted(option.req("europeanExercise")?.req("expirationDate")?)?;
    let strike = option.req("strike")?;
    let price = strike
        .child("price")
        .ok_or_else(|| unsupported("bondOption/strike other than a price"))?;
    let strike = BondStrike::Clean(price.req("strikePrice")?.decimal()?);
    let kind = match option.req_text("optionType")? {
        "Call" => OptionKind::Call,
        "Put" => OptionKind::Put,
        other => return Err(unsupported(format!("optionType={other}"))),
    };
    let mut built_option = BondOption::new(
        CallableBond::new(underlying, Vec::new()),
        expiry,
        strike,
        kind,
    )
    .map_err(built)?;
    if let Some(settles) = option.child("settlementDate") {
        built_option = built_option
            .settling_on(adjusted(settles)?)
            .map_err(built)?;
    }
    let notional = option.req("notionalAmount")?.req("amount")?.decimal()?;
    let sign = if ctx.is_us(option, "buyer")? {
        1.0
    } else {
        -1.0
    };
    let components = vec![Component {
        suffix: String::new(),
        instrument: AnyInstrument::BondOption(Box::new(built_option)),
        quantity: sign * notional / face,
    }];
    Ok(product_read(with_premiums(
        components, option, ctx, "premium",
    )?))
}

/// Reads a term `repo` on the master's bond: the cash the near leg states,
/// at the stated fixed rate or a compounded overnight rate, with the
/// reporting party lending cash where it buys the collateral. A repo with a
/// `callingParty` and no `farLeg` is open: it is held open on the cash
/// currency's general-collateral repo calendar.
#[allow(clippy::too_many_lines)]
pub(crate) fn read_repo<'a, 'd>(
    repo: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    repo.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "fixedRateSchedule",
            "floatingRateCalculation",
            "dayCountFraction",
            "callingParty",
            "noticePeriod",
            "duration",
            "initialMargin",
            "nearLeg",
            "farLeg",
            "bond",
        ],
        None,
    )?;
    let open = repo.has("callingParty");
    if open && repo.has("farLeg") {
        return Err(unsupported(
            "a callable term repo (callingParty with a farLeg)",
        ));
    }
    match (repo.child("duration").map(El::text), open) {
        (None, _) | (Some("Term"), false) | (Some("Open"), true) => {}
        (Some(other), _) => return Err(unsupported(format!("repo/duration={other}"))),
    }
    let near = repo.req("nearLeg")?;
    let far = if open {
        None
    } else {
        Some(repo.req("farLeg")?)
    };
    for leg in std::iter::once(near).chain(far) {
        leg.only(
            &[
                "buyerPartyReference",
                "sellerPartyReference",
                "settlementDate",
                "settlementAmount",
                "settlementCurrency",
                "deliveryMethod",
                "deliveryDate",
                "collateral",
            ],
            None,
        )?;
    }
    let cash = near.req("settlementAmount")?;
    let currency: Currency = cash.req("currency")?.parse()?;
    // An open repo rolls its far date on the currency's general-collateral
    // calendar, the one its repo curve's template advances on.
    let open_calendar = if open {
        let Some(crate::statics::templates::AnyTemplate::Repo(t)) =
            crate::statics::templates::registry::lookup(&format!("{currency}-GC-REPO"))
        else {
            return Err(unsupported(format!(
                "an open repo in {currency}, which has no general-collateral repo calendar"
            )));
        };
        Some(t.calendar.name().to_string())
    } else {
        None
    };
    let rate = match (
        repo.child("fixedRateSchedule"),
        repo.child("floatingRateCalculation"),
    ) {
        (Some(fixed), None) => RepoRate::Fixed(fixed.req("initialValue")?.decimal()?),
        (None, Some(floating)) => {
            let scheme = floating.req_text("floatingRateIndex")?;
            let index = super::index::overnight(scheme)
                .ok_or_else(|| unsupported(format!("a repo floating on {scheme}")))?;
            let spread = floating
                .child("spreadSchedule")
                .map(|s| s.req("initialValue").and_then(El::decimal))
                .transpose()?
                .unwrap_or(0.0);
            RepoRate::Floating {
                index: index.code(),
                spread,
            }
        }
        _ => return Err(unsupported("a repo without exactly one rate")),
    };
    let collateral = near.req("collateral")?;
    let (price, basis) = match (
        collateral.child("cleanPrice"),
        collateral.child("dirtyPrice"),
    ) {
        (Some(p), _) => (p.decimal()?, PriceBasis::Clean),
        (None, Some(p)) => (p.decimal()?, PriceBasis::Dirty),
        (None, None) => {
            return Err(FpmlError::Missing {
                element: "cleanPrice or dirtyPrice".to_string(),
                under: "collateral".to_string(),
            });
        }
    };
    // Margin is collateral value over cash; a haircut h leaves 1 − h of the
    // collateral's value as cash.
    let margin_ratio = match repo.child("initialMargin").and_then(|m| m.child("margin")) {
        None => 1.0,
        Some(m) => {
            let ratio = m.child("marginRatio").map(El::decimal).transpose()?;
            let haircut = m.child("haircut").map(El::decimal).transpose()?;
            if ratio.is_none() && haircut.is_none() {
                return Err(unsupported("initialMargin without a ratio or a haircut"));
            }
            RepoTerms::resolve_margin_ratio(ratio, haircut).map_err(built)?
        }
    };
    let start = adjusted(near.req("settlementDate")?)?;
    let end = match far {
        Some(far) => adjusted(far.req("settlementDate")?)?,
        // A placeholder the open repo replaces with the next business day.
        None => start + jiff::Span::new().days(1),
    };
    let terms = RepoTerms {
        side: if ctx.is_us(near, "buyer")? {
            RepoSide::ReverseRepo
        } else {
            RepoSide::Repo
        },
        currency,
        start,
        end,
        rate,
        day_count: repo.req("dayCountFraction")?.parse()?,
        margin_ratio,
        margin_basis: basis,
    };
    let underlying = bond(repo.req("bond")?, ctx)?;
    let mut built_repo = Repo::new(
        terms,
        underlying,
        crate::RepoAmount::Cash(cash.req("amount")?.decimal()?),
        price,
    )
    .map_err(built)?;
    built_repo.discount = ctx.collateral(currency);
    let instrument = match open_calendar {
        Some(calendar) => AnyInstrument::OpenRepo(Box::new(
            crate::instruments::repo::OpenRepo::new(built_repo, calendar).map_err(built)?,
        )),
        None => AnyInstrument::Repo(Box::new(built_repo)),
    };
    Ok(product_read(vec![Component::product(instrument)]))
}

/// Reads a European or American `equityOption` on one share or index (a
/// Bermudan exercise is refused): the option on the stated number of options
/// times the entitlement, sold where we sell, its premium a fee.
pub(crate) fn read_equity_option<'a, 'd>(
    option: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    option.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "buyerPartyReference",
            "sellerPartyReference",
            "optionType",
            "underlyer",
            "equityExercise",
            "methodOfAdjustment",
            "extraordinaryEvents",
            "strike",
            "numberOfOptions",
            "optionEntitlement",
            "equityPremium",
        ],
        None,
    )?;
    let single = option
        .req("underlyer")?
        .child("singleUnderlyer")
        .ok_or_else(|| unsupported("equityOption/underlyer/basket"))?;
    let asset = single
        .child("equity")
        .or_else(|| single.child("index"))
        .ok_or_else(|| unsupported("equityOption on an underlyer other than a share or index"))?;
    let name = asset.req_text("instrumentId")?;
    let exercise = option.req("equityExercise")?;
    if exercise.has("equityBermudaExercise") {
        return Err(unsupported("equityBermudaExercise"));
    }
    // Limitation: an American option is exercisable from today, whatever
    // commencement date it states; value a later commencement once a book
    // holds one.
    let american = exercise.child("equityAmericanExercise");
    let style = match american {
        Some(a) => a,
        None => exercise.req("equityEuropeanExercise")?,
    };
    let expiry = adjusted(style.req("expirationDate")?)?;
    let currency: Currency = match exercise.child("settlementCurrency") {
        Some(c) => c.parse()?,
        None => asset.req("currency")?.parse()?,
    };
    let kind = match option.req_text("optionType")? {
        "Call" => OptionKind::Call,
        "Put" => OptionKind::Put,
        other => return Err(unsupported(format!("optionType={other}"))),
    };
    let strike = option.req("strike")?.req("strikePrice")?.decimal()?;
    let shares = option.req("numberOfOptions")?.decimal()?
        * option
            .child("optionEntitlement")
            .map(El::decimal)
            .transpose()?
            .unwrap_or(1.0);
    let sign = if ctx.is_us(option, "buyer")? {
        1.0
    } else {
        -1.0
    };
    let mut built_option =
        EquityOption::new(name, currency, kind, strike, expiry, sign * shares).map_err(built)?;
    if american.is_some() {
        built_option = built_option.american().map_err(built)?;
    }
    built_option.collateral = ctx.collateral(currency);
    let components = vec![Component::product(AnyInstrument::EquityOption(Box::new(
        built_option,
    )))];
    Ok(product_read(with_premiums(
        components,
        option,
        ctx,
        "equityPremium",
    )?))
}

/// Reads a `returnSwap` on equities: the total return on its shares against
/// its interest leg's funding.
///
/// helixio's equity total return swap pays every share's full dividend, in
/// one currency, and funds each period at its index's fixing at the period's
/// start, or at a fixed rate. A share or a listed equity index is a name. A
/// return leg with a dividend payout ratio other than one, an FX feature, or a
/// bond or unlisted index underlyer, and
/// an interest leg on an overnight rate (which compounds rather than fixes)
/// are refused by name. Its periods are the stated interim payment dates and
/// the final one, stated or relative to the valuation dates they follow.
#[allow(clippy::too_many_lines)]
pub(crate) fn read_return_swap<'a, 'd>(
    swap: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    swap.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "buyerPartyReference",
            "sellerPartyReference",
            "returnLeg",
            "interestLeg",
            "additionalPayment",
            // Rights to terminate at market value and the disruption events
            // that adjust the shares: neither changes the value.
            "earlyTermination",
            "extraordinaryEvents",
        ],
        None,
    )?;
    let legs: Vec<El<'_, '_>> = swap.children("returnLeg").collect();
    let [ret] = legs.as_slice() else {
        return Err(unsupported("returnSwap without exactly one returnLeg"));
    };
    let ret = *ret;
    for feature in ["fxFeature", "principalExchangeFeatures"] {
        if ret.has(feature) {
            return Err(unsupported(format!("returnLeg/{feature}")));
        }
    }
    let underlyer = ret.req("underlyer")?;
    let singles: Vec<El<'_, '_>> = match underlyer.child("singleUnderlyer") {
        Some(one) => vec![one],
        None => underlyer
            .req("basket")?
            .children("basketConstituent")
            .collect(),
    };
    let currency: Currency = ret
        .req("notional")?
        .req("notionalAmount")?
        .req("currency")?
        .parse()?;
    // The net price is the price after commission, so a stated commission is
    // already in the price the swap books on and is not read again.
    let price = ret.req("rateOfReturn")?.req("initialPrice")?;
    let mut constituents = Vec::new();
    let mut payout: Option<f64> = None;
    for single in singles {
        // An equity index is a name the market quotes a level for, as a
        // share is; one listed on an exchange is one. An index without an
        // exchange (a mortgage or credit index) is not an equity return.
        let listed_index = single.child("index").filter(|i| i.has("exchangeId"));
        let asset = single.child("equity").or(listed_index).ok_or_else(|| {
            let kind = single
                .elements()
                .find(|e| {
                    matches!(
                        e.name(),
                        "bond" | "index" | "convertibleBond" | "mutualFund" | "exchangeTradedFund"
                    )
                })
                .map_or("an underlyer", |e| e.name());
            let kind = if kind == "index" {
                "an index without an exchange"
            } else {
                kind
            };
            unsupported(format!("returnSwap on {kind}"))
        })?;
        let ratio = single
            .child("dividendPayout")
            .and_then(|d| d.child("dividendPayoutRatio"))
            .map(El::decimal)
            .transpose()?
            .unwrap_or(1.0);
        match payout {
            Some(seen) if (seen - ratio).abs() > 1e-12 => {
                return Err(unsupported(format!(
                    "dividendPayoutRatio={ratio} beside {seen} in one basket"
                )));
            }
            _ => payout = Some(ratio),
        }
        let units = single
            .child("openUnits")
            .or_else(|| {
                single
                    .child("constituentWeight")
                    .and_then(|w| w.child("openUnits"))
            })
            .ok_or_else(|| unsupported("an underlyer without openUnits"))?
            .decimal()?;
        let net = single
            .child("underlyerPrice")
            .and_then(|p| p.child("netPrice"))
            .or_else(|| price.child("netPrice"))
            .ok_or_else(|| unsupported("an underlyer without an initial net price"))?;
        constituents.push((
            asset.req_text("instrumentId")?.to_string(),
            units,
            net.req("amount")?.decimal()?,
        ));
    }
    // The return periods: the stated interim payment dates and the final.
    let payments = ret.req("rateOfReturn")?.req("paymentDates")?;
    let mut resets = vec![adjusted(ret.req("effectiveDate")?)?];
    // Stated, or relative to the valuation dates they follow.
    if let Some(interim) = payments.child("paymentDatesInterim") {
        resets.extend(super::swaption::dates(interim)?);
    }
    resets.push(adjusted(payments.req("paymentDateFinal")?)?);
    // A final date restated among the interim ones is the same payment.
    resets.dedup();

    let mut trs = crate::instruments::financing::EquityTotalReturnSwap::basket(
        constituents,
        currency,
        resets,
    )
    .and_then(|t| t.with_dividend_payout(payout.unwrap_or(1.0)))
    .map_err(built)?;
    trs.pay_total_return = ctx.is_us(ret, "payer")?;
    trs.funding_collateral = ctx.collateral(currency);
    if let Some(interest) = swap.child("interestLeg") {
        let notional = interest.req("notional")?.req("notionalAmount")?;
        let funding_ccy: Currency = notional.req("currency")?.parse()?;
        if funding_ccy != currency {
            return Err(unsupported(format!(
                "an interestLeg in {funding_ccy} against a returnLeg in {currency}"
            )));
        }
        trs.funding_notional = Some(notional.req("amount")?.decimal()?);
        let calc = interest.req("interestCalculation")?;
        trs.funding_day_count = calc.req("dayCountFraction")?.parse()?;
        match (
            calc.child("floatingRateCalculation"),
            calc.child("fixedRate"),
        ) {
            (Some(floating), None) => {
                let scheme = floating.req_text("floatingRateIndex")?;
                let margin = floating
                    .child("spreadSchedule")
                    .map(|s| s.req("initialValue").and_then(El::decimal))
                    .transpose()?
                    .unwrap_or(0.0);
                if let Some(index) = super::index::overnight(scheme) {
                    // An overnight rate accumulates its daily prints over the
                    // period, as the stated calculation parameters say;
                    // compounded on its own fixing calendar where none are.
                    let (accumulation, conventions, calendar) = match floating
                        .child("calculationParameters")
                    {
                        Some(params) => super::swap::calculation_parameters(params, None, &index)?,
                        None => (
                            crate::statics::conventions::AccrualCompounding::Compounded,
                            crate::cashflows::legs::ObservationConventions::default(),
                            index.fixing_calendar.clone(),
                        ),
                    };
                    if conventions.cutoff > 0 {
                        return Err(unsupported(
                            "calculationParameters/lockout on an interestLeg",
                        ));
                    }
                    trs = trs
                        .with_overnight_funding(
                            index.code(),
                            margin,
                            crate::instruments::financing::OvernightFunding {
                                accumulation,
                                conventions,
                                calendar: calendar.name().to_string(),
                                index_day_count: index.day_count,
                            },
                        )
                        .map_err(built)?;
                } else {
                    let tenor = floating.req("indexTenor")?;
                    let tenor = crate::statics::time::period::Period::new(
                        tenor.req("periodMultiplier")?.integer()?,
                        match tenor.req_text("period")? {
                            "M" => crate::statics::time::period::PeriodUnit::Month,
                            "W" => crate::statics::time::period::PeriodUnit::Week,
                            "Y" => crate::statics::time::period::PeriodUnit::Year,
                            _ => return Err(tenor.req("period")?.bad_value("not W, M or Y")),
                        },
                    );
                    trs.funding_index = Some(super::index::resolve(scheme, &tenor)?.code());
                    trs.funding_margin = margin;
                    trs.funding_gearing = 1.0;
                }
            }
            (None, Some(fixed)) => {
                trs.funding_index = None;
                trs.funding_gearing = 0.0;
                trs.funding_margin = fixed
                    .child("initialValue")
                    .map_or_else(|| fixed.decimal(), El::decimal)?;
            }
            _ => return Err(unsupported("an interestLeg without exactly one rate")),
        }
    }
    let mut components = vec![Component::product(AnyInstrument::EquityTotalReturnSwap(
        Box::new(trs),
    ))];
    let mut fees = 0;
    for p in swap.children("additionalPayment") {
        if let Some(fee) = payment(p, ctx)? {
            fees += 1;
            components.push(Component {
                suffix: format!("/fee/{fees}"),
                instrument: fee,
                quantity: 1.0,
            });
        }
    }
    Ok(product_read(components))
}
