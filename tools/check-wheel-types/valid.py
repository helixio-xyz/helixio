"""A typed client of the installed package, using synthetic inputs."""

from datetime import date, datetime, timedelta
from pathlib import Path
import sys
from typing import assert_type

import helixio as hlx


def basket_option(expiry: date) -> None:
    trade = hlx.products.basket_option(
        [dict(name="A", currency="USD", weight=2., volatility=.20, yield_rate=0.)],
        "USD", expiry=expiry, kind="call", strike=200., payoff="basket", correlations=[[1.]],
    )
    assert_type(trade, hlx.Instrument)


def bond_trs(bond: hlx.products.FixedRateBond, resets: list[date | str]) -> None:
    trade = hlx.products.bond_total_return_swap(
        bond, notional=1e6, initial_price=100., reset_schedule=resets, repo_key="GC",
        coupon_treatment="reinvested", reinvestment_horizon=hlx.products.ReinvestmentHorizon.Maturity,
        funding_valuation=hlx.products.FundingValuation.Accrual, funding_rate=.036,
    )
    assert_type(trade, hlx.Instrument)
    full = hlx.products.bond_total_return_swap(
        bond, notional=1e6, initial_price=100., reset_schedule=resets,
        subproduct=hlx.products.TrsFunding.FullyFunded,
    )
    assert_type(hlx.bonds.trs_funding(full), dict[str, float])


def repo_with_haircut(bond: hlx.products.FixedRateBond, start: date) -> None:
    trade = hlx.templates.get("USD-GC-REPO").repo(
        start, "3M", side="reverse", collateral=bond, price=101., face=1e6,
        rate=.035, haircut=.10,
    )
    assert_type(trade, hlx.Instrument)


def repo_readings(repo: hlx.Instrument, market: hlx.MarketContext) -> None:
    assert_type(hlx.bonds.package_par_rate(repo, market), float)


def dataframe_exports(report: hlx.Records) -> None:
    # These conversions are available when their respective extras are installed.
    report.to_pandas()
    report.to_polars()


package = Path(hlx.__file__).resolve().parent
assert package.is_relative_to(Path(sys.prefix).resolve()), package
for filename in ("py.typed", "_core.pyi"):
    assert (package / filename).is_file(), filename

as_of = date(2026, 1, 2)
curve = hlx.curves.DiscountCurve.flat(as_of, 0.03)
market = hlx.MarketContext(as_of).with_discount("USD", curve).with_projection("USD-SOFR", curve)
assert_type(market.as_of(), date | None)
assert_type(market.refresh(), hlx.MarketContext)
assert_type(curve.discount("2027-01-04"), float)

swap = hlx.products.vanilla_swap(
    "USD", date(2026, 1, 6), "2028-01-06",
    fixed_rate=0.032, index="USD-SOFR", notional=1_000_000,
    side="receiver",
)
assert_type(swap, hlx.Instrument)
book = hlx.Book().add("swap", swap).attach_market(market)
assert_type(book.npv(), float)
report = book.report([hlx.risk.NPV, hlx.risk.rates.DV01])
assert_type(report, hlx.Records)
assert len(report) > 0

try:
    swap.npv(hlx.MarketContext(as_of))
except hlx.MissingMarketInputError as exc:
    assert_type(exc.key, str)
    assert_type(exc.trade, str | None)
else:
    raise AssertionError("an empty market must report missing inputs")

two_factor = hlx.models.Gaussian2(0.03, 0.20, 0.010, 0.006, -0.4)
assert_type(two_factor.ratchet_swap(
    hlx.curves.DiscountCurve.flat(as_of, 0.03),
    [date(2027, 1, 4), date(2028, 1, 4)],
    [(1., 1000., 0.03, None)], (0.03, 0.005, 0.004), paths=128,
), tuple[float, float])

credit_market = market.with_credit_curve(
    "ACME/SeniorUnSec/XR14/USD", hlx.curves.SurvivalCurve.flat_hazard(as_of, 0.02), 0.40
)
spot_cds = hlx.products.credit_default_swap(as_of, "ACME", "USD", "5Y", notional=1e6, coupon=0.01)
assert_type(hlx.credit.cds_jump_to_default(spot_cds, credit_market), float)
expiry = date(2026, 11, 20)
forward_cds = hlx.products.credit_default_swap(expiry, "ACME", "USD", "5Y", notional=1e6, coupon=0.01)
premium = hlx.credit.cds_option_value(
    forward_cds, expiry, strike=0.012, vol=0.45, side="payer", market=credit_market
).npv
assert_type(hlx.credit.cds_option_implied_vol(
    forward_cds, expiry, strike=0.012, premium=premium, side="payer", market=credit_market
), float)

index_id = "CDX.NA.IG.46v1"
index_market = market.with_credit_curve(
    index_id, hlx.curves.SurvivalCurve.flat_hazard(as_of, 0.012), 0.40
).with_base_correlation(index_id, hlx.curves.BaseCorrelation([(0.03, 0.28), (0.07, 0.42)]))
mezz = hlx.products.cdo_tranche(
    "CDX.NA.IG", as_of, 46, "5Y", pool_notional=1e6, attach=0.03, detach=0.07, coupon=0.01
)
assert_type(hlx.credit.tranche_correlation_risk(mezz, index_market), tuple[float, float])

note = hlx.products.fixed_rate_bond(
    "USD", as_of, "2029-01-02", coupon=0.025, frequency="6M", day_count="30/360",
)
assert_type(hlx.products.lattice_convertible(
    note, equity="SYN", conversion_ratio=1.5, conversion_start=as_of,
    credit_spread=0.012, calls=[("2028-01-02", 105.0)],
), hlx.Instrument)
assert_type(hlx.products.fx_quanto(
    "EUR", "USD", base_amount=1000.0, kind="call", strike=1.1, expiry="2027-01-02",
    settlement="GBP", conversion=0.75, cross_vol=0.1, correlation=-0.2,
), hlx.Instrument)
mortgage = hlx.products.mortgage_pool(
    "USD", as_of, original_months=60, remaining_months=60,
    original_balance=100_000., wac=0.05, pass_through=0.046, psa=100.,
)
assert_type(hlx.bonds.mortgage_oas_risk(mortgage, curve, 0.006, keys=[5.0]), hlx.Records)
assert_type(hlx.bonds.mortgage_oas(mortgage, curve, 101.0, response=5.0), float)
assert_type(hlx.bonds.mortgage_burnout(
    mortgage, curve, slow_share=0.3, slow_response=0.5, response=5.0, spread=0.006,
), hlx.Records)
assert_type(hlx.models.fx_path_risk("arithmetic", 1.1, 1.1, [1.0], 0.04, 0.02, 0.1), hlx.Records)
lattice = hlx.products.lattice_convertible(
    note, equity="SYN", conversion_ratio=1.5, conversion_start=as_of,
)
assert_type(hlx.bonds.convertible_risk(lattice, curve, 60., 0.2, grids=[64]), hlx.Records)


def mortgage_conventions(start: date) -> None:
    pool = hlx.products.mortgage_pool(
        "USD", start, original_months=36, remaining_months=24, original_balance=250000.,
        wac=.05, pass_through=.044, cpr=.08, frequency="Quarterly", day_count="ACT/360",
        payment_calendar="USNY", payment_convention="Following", same_month=False,
    )
    bey = hlx.bonds.mortgage_bond_equivalent_yield(.04)
    clean = hlx.bonds.mortgage_sifma_price(pool, start, bey)
    assert_type(hlx.bonds.mortgage_sifma_yield(pool, start, clean), float)
    assert_type(hlx.bonds.mortgage_monthly_yield(bey), float)


def rate_vol_conventions(grid: hlx.vols.RateVolSurface) -> None:
    linear = grid.with_linear_volatility(True)
    assert_type(linear.linear_volatility(), bool)
    spec = hlx.vols.SabrSpec("hagan_normal", .5, 0., vega_weighted=False)
    assert_type(spec.vega_weighted, bool)


def sabr_interpolation(surface: hlx.vols.SabrVolSurface, forwards: list[list[float]]) -> None:
    spec = hlx.vols.SabrSpec("hagan_normal", .5, 0., interpolate_alpha=True)
    assert_type(spec.interpolate_alpha, bool)
    assert_type(surface.with_alpha_interpolation(forwards).interpolates_alpha(), bool)


def convertible_terms(bond: hlx.products.FixedRateBond, curve: hlx.curves.DiscountCurve, start: date) -> None:
    note = hlx.products.lattice_convertible(
        bond, equity="SYN", conversion_ratio=2., conversion_start=start,
        spreads=[(1.2, 0.013), (3., 0.018)], trigger=55., protection=0.7,
    )
    hlx.bonds.convertible_risk(note, curve, 49., 0.24, trigger=None, spreads=[])


def funding(start: datetime, end: datetime) -> None:
    contract = hlx.products.LinearPerpetual("SYN", quote="USD", settlement="USD")
    activity = hlx.risk.PositionActivity("SYN", contract, opening_quantity=1., closing_quantity=1.)
    policy = hlx.risk.FundingPolicy(convergence_hours=8., interest_rate=1e-5, interest_bound=5e-5, max_rate=None)
    rate = hlx.risk.FundingRate(start, policy.hourly_rate(hlx.risk.funding_premium(99., 101., 100.)), 100.)
    report = hlx.risk.accrue_funding(
        activity, start, end, rates=[rate], max_rate_age=timedelta(days=1), settlements=[start])
    assert_type(report.payments, list[hlx.risk.FundingPayment])
    assert_type(report.payments[0].time, datetime)
    assert_type(report.records(), hlx.Records)
    index = [hlx.risk.FundingIndex(start, 0.), hlx.risk.FundingIndex(end, .1)]
    hlx.risk.accrue_funding(activity, start, end, index=index, opening_accrued=.1)
    assert_type(
        hlx.risk.periodic_funding(activity, [rate], start, end, period_hours=1.), list[hlx.risk.FundingPayment])


def ledger(start: datetime, end: datetime) -> None:
    contract = hlx.products.LinearPerpetual("SYN", quote="USD", settlement="USD")
    events = [
        hlx.risk.LedgerEvent.trade("a", start, 1., 100., fee=.1, settlement_price=None),
        hlx.risk.LedgerEvent.settlement("b", start, 101., sequence=1),
    ]
    opened = hlx.risk.PerpetualLedger(contract, start, cash=5.)
    replayed = opened.replay(events, end, rates=[hlx.risk.FundingRate(start, 0., 100.)], max_rate_age=timedelta(days=1))
    assert_type(replayed, hlx.risk.PerpetualLedger)
    assert_type(replayed.average_entry, float | None)
    assert_type(replayed.equity(100.), float)
    assert_type(replayed.records(), hlx.Records)


def other_settlements(start: datetime) -> None:
    inverse = hlx.products.InversePerpetual("BTC", quote="USD", multiplier=100., quantity_increment=1.)
    quanto = hlx.products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=1e-6)
    assert_type(inverse.notional(1., 50_000.), float)
    assert_type(hlx.risk.PerpetualLedger(inverse, start).quantity, float)
    assert_type(hlx.risk.PerpetualLedger(quanto, start).quantity, float)


def perpetual_reports(start: datetime, end: datetime) -> None:
    definition = hlx.products.PerpetualDefinition(
        "Venue", "1", "SYN-PERP", start, underlying="SYN", quote="USD", settlement="USD", multiplier=1.,
        quantity_increment=0., unresolved=["max_rate"],
        evidence=[hlx.products.TermEvidence("max_rate", "1%", "page", start)])
    found = hlx.products.PerpetualDefinitions([definition]).in_force("Venue", "1", "SYN-PERP", start)
    assert_type(found, hlx.products.PerpetualDefinition)
    opened = hlx.risk.PerpetualLedger(found.contract(), start)
    closed = opened.replay([hlx.risk.LedgerEvent.trade("a", start, 1., 100.)], end)
    assert_type(closed.funding_history(), list[hlx.risk.FundingPayment])
    rate = hlx.risk.FundingRate(start, 0., 100.)
    assert_type(
        closed.project_funding(end + timedelta(hours=1), rates=[rate], max_rate_age=timedelta(days=9)),
        hlx.risk.FundingAccrual)
    prices = hlx.risk.PerpetualPrices(end, index=100., mark=101.)
    value = hlx.risk.value_perpetual(closed, prices, funding_hours=8., max_price_age=timedelta(0))
    assert_type(value.fair_basis, float | None)
    row = hlx.risk.attribute_perpetual("T1", "SYN-PERP", opened, closed, closing_mark=101.)
    assert_type(row.total(), float)
    statement = hlx.risk.SubaccountStatement("7", "USD", start, end, positions={"SYN-PERP": 1.}, fees=0.)
    report = hlx.risk.reconcile_subaccount([row], statement)
    assert_type(report.differences(.01), list[hlx.risk.StatementLine])


def delta_hedge(start: datetime, expiry: datetime, end: datetime) -> None:
    call = hlx.products.ListedOption("SYN", quote="USD", strike=100., expiry=expiry, kind="call")
    contract = hlx.products.LinearPerpetual("SYN", quote="USD", settlement="USD")
    package = hlx.products.OptionPackage([hlx.products.PackageLeg(call, 1.)])
    assert_type(package.legs, list[hlx.products.PackageLeg])
    assert_type(
        package.legs[0].contract,
        hlx.products.LinearPerpetual | hlx.products.SpotPair | hlx.products.ListedOption,
    )
    assert_type(hlx.products.OptionPackage.covered_call(contract, call, 1.), hlx.products.OptionPackage)
    observations = [
        hlx.risk.PackageObservation(
            time,
            [hlx.risk.LegObservation(hlx.risk.MarkPrice(time, 5.), hlx.risk.OptionMarket(time, 105., .5))],
            [None], financing_rate=.01,
        )
        for time in (start, expiry)
    ]
    hedge = hlx.risk.PerpetualHedge(contract, [], initial_margin_rate=.1, maintenance_margin_rate=.05)
    report = hlx.risk.replay_delta_hedge(
        package, [hlx.risk.LegExecution(5.)], [hedge], observations, end, max_mark_age=timedelta(0))
    assert_type(report.attribution(), hlx.risk.HedgeAttribution)
    assert_type(report.hedge("SYN"), hlx.risk.HedgePnl | None)
    assert_type(report.rebalance_records(), hlx.Records)
def portfolio_margin(as_of: datetime) -> None:
    r = hlx.risk
    rate = r.MarginRate(initial=1., maintenance=.8)
    scenarios = r.MarginScenario.grid(.035, 4) + [r.MarginScenario(-.66, r.MarginVolShock.Up, dampening=.12)]
    assert_type(scenarios, list[r.MarginScenario])
    assert_type(scenarios[0].vol_shock, r.MarginVolShock)
    rules = r.UnderlyingMarginRules(
        scenarios=scenarios,
        vol_shock=r.VolShockRules(
            up=.4, down=.25, short_term_power=.3, long_term_power=.13, min_days=1.,
            min_vol_up=.5, min_vol_down=0.),
        skew=r.SkewRules(
            linear_cap=.25, linear_cap_slope=-.1, abs_cap=.25, abs_cap_slope=-.1,
            min_width=.01, width_scale=4., width_vol=.6),
        forward=r.ForwardRules(up=.035, down=-.035, add_factor=.5, mult_factor=2.),
        discount=r.OptionDiscountRules(long_factor=.98, long_rate=.1, short_factor=1.02, short_rate=.1),
        loss_factor=rate, perpetual_rate=rate, short_option_rate=rate)
    call = hlx.products.ListedOption("SYN", quote="USDC", strike=100., expiry=as_of, kind="call")
    perpetual = hlx.products.LinearPerpetual("SYN", quote="USDC", settlement="USDC")
    token = r.MarginCollateral("wSYN", 1., price=100., haircut=rate)
    bucket = r.MarginBucket(
        "SYN", spot=100., rules=rules, collateral=[token],
        options=[r.MarginOption("call", call, -1., forward=100., vol=.5, discount=1.)],
        perpetuals=[r.MarginPerpetual("hedge", perpetual, 1., price=100.)])
    account = r.MarginAccount("USDC", cash=100., buckets=[bucket], rules=r.AccountMarginRules(
        confidence_threshold=.55, confidence_scale=.4, peg_threshold=.99, peg_factor=4.))
    margin = r.portfolio_margin(account, as_of=as_of)
    assert_type(margin.initial_margin, float)
    assert_type(margin.records(), hlx.Records)
    stress = r.stress_margin_account(account, [r.UnderlyingStress("SYN", spot_shock=-.3)], as_of=as_of)
    assert_type(stress.total(), float)
    assumed = r.CloseoutAssumption("SYN", price_spread=.001, vol_spread=.02, linear_depth=1., option_depth=1.)
    assert_type(r.closeout_cost(account, [assumed], as_of=as_of), r.MarginStress)


def standard_margin(as_of: datetime) -> None:
    r = hlx.risk
    rate = r.MarginRate(initial=.15, maintenance=.09)
    rules = r.StandardMarginRules(
        markets=[r.StandardMarketRules("SYN", perpetual_rate=rate, short_options=r.ShortOptionRules(
            call_spot=rate, call_floor=.12, put_spot=rate, put_strike=rate, uncovered_call=rate))],
        collateral=[r.CollateralRule("wSYN", haircut=rate, borrow_haircut=rate)],
        contingency=r.AccountMarginRules(
            confidence_threshold=.55, confidence_scale=1., peg_threshold=.99, peg_factor=2.))
    universes = [r.RiskUniverse("main", settlement="USDC", managers=[r.MarginManager("1", rules), r.MarginManager("2")])]
    assert_type(r.resolve_margin_manager(universes, "1"), tuple[r.RiskUniverse, r.MarginManager])
    call = hlx.products.ListedOption("SYN", quote="USDC", strike=100., expiry=as_of, kind="call")
    perpetual = hlx.products.LinearPerpetual("SYN", quote="USDC", settlement="USDC")
    orders = [
        r.OpenOrder(r.MarginOption("sell", call, -1., forward=100., vol=.5, discount=1.), 5.),
        r.OpenOrder(r.MarginPerpetual("buy", perpetual, 1., price=100.), price=99.)]
    account = r.StandardMarginAccount(
        "1", cash=100., collateral=[r.CollateralBalance("wSYN", 1., price=100.)],
        markets=[r.StandardMarket("SYN", spot=100., orders=orders)])
    margin = r.standard_margin(account, universes, as_of=as_of)
    assert_type(margin.available_funds(), float)
    assert_type(margin.leverage(), float | None)
    assert_type(margin.records(), hlx.Records)


def intraday_pnl(start: datetime, end: datetime) -> None:
    contract = hlx.products.LinearPerpetual("SYN", quote="USDC", settlement="USDC")
    activity = hlx.risk.PositionActivity(
        "SYN", contract, closing_quantity=1., closing_mark=hlx.risk.MarkPrice(end, 101.),
        fills=[hlx.risk.PositionFill(start, 1., 100., reference_price=None, sequence=1)],
        funding=[hlx.risk.FundingPayment(start, -.1)],
        fees=[hlx.risk.FeePayment(start, .1)],
    )
    spot = hlx.risk.PositionActivity(
        "SPOT", hlx.products.SpotPair("SYN", "USDC"),
        transfers=[hlx.risk.PositionTransfer(start, 1., 100., average_entry=99.)],
    )
    call = hlx.products.ListedOption("SYN", quote="USDC", strike=100., expiry=start, kind="call")
    market = hlx.risk.OptionMarket(start, 101., .5, discount=1.)
    assert_type(call.model_price(market, start), float)
    chain = hlx.vols.OptionChain(end, start, 100., [(90. + 5. * i, "call", .5 + .01 * i) for i in range(6)])
    fit = hlx.vols.calibrate_listed_vols("SYN", [chain], quote="USDC")
    assert_type(fit.svi.greeks(call, start, hlx.vols.SmileDynamics.StickyDelta), hlx.risk.ListedOptionGreeks)
    option = hlx.risk.PositionActivity(
        "CALL", call, opening_quantity=1., opening_mark=hlx.risk.MarkPrice(start, 1.),
        settlement=hlx.risk.OptionSettlement(start, -1., 1.),
        opening_market=market, closing_market=market,
    )
    report = hlx.risk.explain_intraday_pnl([activity, spot, option], start, end, max_mark_age=timedelta(minutes=1))
    assert_type(report.total(), float)
    assert_type(report.settlement, str | None)
    assert_type(report.option_records(), hlx.Records)
    assert_type(report.records(), hlx.Records)


def crypto_booking(cutoff: datetime, expiry: datetime) -> None:
    option = hlx.products.CryptoOption(
        "BTC", strike=100., kind="put", trading_cutoff=cutoff, expiry=expiry,
        index="BTC/USD", premium_currency="USD", settlement_currency="USD", cash_asset="USD",
    )
    ledger = hlx.risk.CryptoOptionLedger(option)
    ledger.fill("buy", cutoff, quantity=1., price=4., fee=1.)
    ledger.settle("expiry", expiry, quantity=-1., final_index=90.)
    assert_type(ledger.cash("USD"), float)
