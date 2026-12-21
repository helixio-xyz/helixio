"""Independent cashflows, carry parity and multiple-root checks on synthetic markets."""
import datetime as dt
import math
import pickle

import helixio as h
import pytest

TODAY = "2027-02-18"
END = "2028-02-18"
DATES = [END, "2028-08-18", "2029-02-18"]
S = h.dates.Schedule.from_dates(DATES)
T = h.templates.get("EUR-EURIBOR-6M-IRS")
B = "EUR-EURIBOR-6M-3M-BASIS"
A, Z = "EUR-EURIBOR-3M", "EUR-EURIBOR-6M"


def market(vol=0.22):
    zero = h.curves.DiscountCurve.flat(TODAY, 0.)
    return (h.MarketContext(TODAY).with_discount("EUR", zero)
            .with_projection(A, zero).with_projection(Z, zero)
            .with_discount("USD", h.curves.DiscountCurve(TODAY, [(END, 0.972)]))
            .with_equity_spot("SIM", 105.)
            .with_equity_vols("SIM", h.vols.FutureOptionVolSurface.flat(TODAY, vol)))


def strip():
    return h.legs.fixed_rate_coupons(S, DATES[1:], "EUR", fixed_rate=[.032, .041],
                                 notional=[720., 960.], day_count="ACT/360")


def test_drawdown_and_settlement():
    bond = T.generic_bond(h.Leg(strip()[::-1], "receive", "EUR"), settlement_days=2,
                          issue="2027-02-17")
    bond = pickle.loads(pickle.dumps(bond))
    m = market()
    amounts = [720*.032*182/360, -240, 960*.041*184/360, 960]
    assert bond.cashflow_records(m)["amount"] == pytest.approx(amounts)
    assert bond.npv(m) == pytest.approx(sum(amounts))
    status = bond.bond_status(TODAY)
    assert status["settlement"] == [dt.date(2027, 2, 22)]
    assert status["outstanding"] == [720]
    assert status["next_coupon_rate"] == [.032]
    assert bond.bond_status("2029-03-01")["is_expired"] == [1]
    price = bond.bond_settlement(m, DATES[1], yield_=.034)
    assert price["outstanding"] == [960]
    assert price["accrued"] == [0]
    assert bond.bond_settlement(m, DATES[1], clean_price=price["clean_price"][0])["yield"] == pytest.approx([.034])


def test_explicit_redemption_and_detached_coupon():
    cash = h.legs.redemption("EUR", DATES[-1], amount=1017.)
    leg = h.Leg([cash], "receive", "EUR")
    bond = T.generic_bond(leg, face=1000)
    assert bond.bond_settlement(market(), END)["dirty_price"] == pytest.approx([101.7])
    with pytest.raises(ValueError):
        T.generic_bond(leg)
    with pytest.raises(ValueError):
        T.generic_bond(leg, face=1000, issue=DATES[-1])
    explicit = T.generic_bond(h.Leg([*strip(), cash], "receive", "EUR"), face=1000, ex_days=3)
    report = explicit.bond_settlement(market(), "2028-08-17")
    assert report["accrued"] == pytest.approx([-720*.032/360/10])
    assert report["settlement_value"] == pytest.approx([1017+960*.041*184/360])


def floating(index, side, face, spread):
    return h.Leg(h.legs.ibor_coupons(S, DATES[1:], "EUR", index=index, notional=face,
                                  spread=spread, gearing=[0., 1.12], day_count="ACT/360"), side, "EUR")


@pytest.mark.parametrize("intermediate", [True, False])
@pytest.mark.parametrize("final", [True, False])
def test_two_fair_spreads_and_principal(intermediate, final):
    a = floating(A, "pay", [840., 630.], .003)
    z = floating(Z, "receive", 710., .005)
    m = market()
    swap = h.products.float_float_swap(B, a, z, intermediate_exchange=intermediate, final_exchange=final)
    w = [-(840*182+630*184)/360, 710*366/360]
    pv = [w[0]*.003-210*intermediate-630*final, w[1]*.005+710*final]
    report = swap.float_float_report(m)
    assert report["npv"] == pytest.approx(pv)
    assert report["bps"] == pytest.approx([v/10000 for v in w])
    assert report["fair_spread"] == pytest.approx([.003-sum(pv)/w[0], .005-sum(pv)/w[1]])
    assert pickle.loads(pickle.dumps(swap)).npv(m) == pytest.approx(sum(pv))
    with pytest.raises(ValueError):
        h.templates.get(B).float_float_swap(a, a)


def option(kind="up_out", q=0., cash=(), grid=200):
    return h.products.equity_option("SIM", "USD", strike=108., expiry=END, kind="call",
        barrier=135. if kind.startswith("up") else 81., barrier_kind=kind,
        dividend_yield=q, dividends=list(cash), grid=grid)


def test_multiple_roots_are_bracket_specific():
    o, m = option(), market()
    for lo, hi, expected in [(.025, .12, .03552769698438), (.12, .7, .24721107212509)]:
        root = o.implied_vol(m, 1.5, min_vol=lo, max_vol=hi, accuracy=1e-11)
        assert root == pytest.approx(expected, abs=1e-9)
        assert o.npv(market(root)) == pytest.approx(1.5, abs=1e-8)
    for kw in [dict(min_vol=.025, max_vol=.7), dict(min_vol=.12, max_vol=.12),
               dict(min_vol=.12, max_vol=.7, max_evaluations=3)]:
        with pytest.raises(h.PricingError):
            o.implied_vol(m, 1.5, **kw)


@pytest.mark.parametrize("side", ["down", "up"])
@pytest.mark.parametrize("q", [-.007, 0., .016, .041])
def test_in_out_equals_prepaid_call(side, q):
    prepaid = 105*math.exp(-q)
    d = math.log(prepaid/(108*.972))/.22 + .11
    cdf = lambda x: .5*math.erfc(-x/math.sqrt(2))
    expected = prepaid*cdf(d)-108*.972*cdf(d-.22)
    assert sum(option(side+k,q).npv(market()) for k in ["_in","_out"]) == pytest.approx(expected, abs=1e-10)


def test_dividend_jump_and_grid_refinement():
    # A terminal cash drop turns a call into a call struck higher by that amount.
    cash = [(END, 3.)]
    d = math.log(105/(111*.972))/.22+.11
    target = 105*.5*math.erfc(-d/math.sqrt(2))-111*.972*.5*math.erfc((.22-d)/math.sqrt(2))
    totals = [sum(option(k,cash=cash,grid=n).npv(market()) for k in ("up_in","up_out")) for n in (160, 480)]
    assert abs(totals[1]-target) < .004
    assert abs(totals[1]-target) < abs(totals[0]-target)
    o = option("down_out", cash=[("2027-06-30",1.8),("2027-12-15",.75)],grid=100)
    assert o.implied_vol(market(),min_vol=.08,max_vol=.45) == pytest.approx(.22,abs=1e-7)
    assert pickle.loads(pickle.dumps(o)).npv(market()) < option("down_out").npv(market())


def test_compound_accrual_and_valuation_date_principal():
    leg = h.Leg(strip(), "receive", "EUR")
    bond = h.products.generic_bond("EUR-EURIBOR-6M-IRS", leg, compounds_per_year=4)
    report = bond.bond_settlement(market(), "2028-05-18")
    assert report["accrued"] == pytest.approx([100*((1+.032/4)**(4*90/360)-1)])
    payments = h.Leg([h.legs.redemption("EUR", TODAY, amount=14),
                      h.legs.redemption("EUR", END, amount=320)], "receive", "EUR")
    assert T.generic_bond(payments, face=320).npv(market()) == 320
    assert T.generic_bond(payments, face=320, include_today=True).npv(market()) == 334


def test_fair_spread_repriced_and_expired():
    t = h.templates.get(B)
    a = floating(A, "pay", [980., 775.], .001)
    z = floating(Z, "receive", 690., .006)
    swap = t.float_float_swap(a, z)
    m = market()
    result = swap.float_float_report(m, reprice=True)
    par = floating(Z, "receive", 690., result["fair_spread"][1])
    assert t.float_float_swap(a, par).npv(m) == pytest.approx(0., abs=1e-8)
    late = "2030-01-09"
    curve = h.curves.DiscountCurve.flat(late, .01)
    expired = h.MarketContext(late).with_discount("EUR",curve).with_projection(A,curve).with_projection(Z,curve)
    report = swap.float_float_report(expired)
    assert report["npv"] == [0., 0.]
    assert all(math.isnan(x) for x in report["fair_spread"])


def test_cms_basis_requires_surface():
    cms = h.Leg(h.legs.cms_coupons(S, DATES[1:], "EUR-EURIBOR-6M-IRS", "7Y",
                               notional=900., day_count="ACT/360"), "receive", "EUR")
    paid = floating(A, "pay", 880., .0012)
    x = h.templates.get(B).float_float_swap(paid, cms)
    with pytest.raises(h.PricingError):
        x.npv(market())
    surface = h.vols.RateVolSurface([.25, 4.], [1., 10.], [[.007]*2]*2, "normal")
    m = market().with_swaption_vols("EUR", surface)
    assert x.npv(m) == pytest.approx(paid.npv(m)+cms.npv(m))


def test_invalid_dividends_and_expired_barrier():
    for cash in [[("2029-01-01", 1.)], [(END, -2.)]]:
        with pytest.raises(ValueError):
            option(cash=cash)
    with pytest.raises(ValueError):
        option(grid=8)
    with pytest.raises(h.PricingError, match="expired"):
        option().implied_vol(h.MarketContext(END)
            .with_discount("USD",h.curves.DiscountCurve.flat(END,.014))
            .with_equity_spot("SIM",105.).with_equity_vols("SIM",h.vols.FutureOptionVolSurface.flat(END,.22)))


def test_absorbing_density_across_a_cash_dividend():
    # One cash payment. Condition on the pre-dividend spot and integrate
    # the continuation against the density of paths surviving the first leg.
    from math import exp, log, sqrt, erfc, pi
    spot, barrier, strike, cash = 105., 81., 108., 1.7
    sigma, q, r = .22, .013, -log(.972)
    start = dt.date.fromisoformat(TODAY)
    ex = dt.date(2027, 8, 23)
    u = (ex-start).days/365
    t = 1-u
    drift = r-q-.5*sigma*sigma

    def call(x):
        z = (log(x/strike)+drift*t)/(sigma*sqrt(t))
        asset = x*exp(-q*t)*erfc(-(z+sigma*sqrt(t))/sqrt(2))
        debt = strike*exp(-r*t)*erfc(-z/sqrt(2))
        return .5*(asset-debt)

    def integrand(z):
        pre = spot*exp(drift*u+sigma*sqrt(u)*z)
        post = pre-cash
        survival = 1-exp(-2*log(spot/barrier)*log(pre/barrier)/(sigma*sigma*u))
        reflection = (barrier/post)**(2*drift/sigma**2)
        return exp(-z*z/2)*survival*(call(post)-reflection*call(barrier**2/post))

    left = (log((barrier+cash)/spot)-drift*u)/(sigma*sqrt(u))
    step = (10-left)/2000
    target = exp(-r*u)*step/sqrt(2*pi)*sum(integrand(left+(j+.5)*step) for j in range(2000))
    fine = option("down_out", q, [(ex, cash)], 960)
    coarse = option("down_out", q, [(ex, cash)], 200)
    # Under 0.2 cents of premium on this 105-unit share.
    assert abs(fine.npv(market())-target) < .002
    assert abs(fine.npv(market())-target) < abs(coarse.npv(market())-target)


def test_collared_leg_fair_shift_reprices():
    t = h.templates.get(B)
    paid = floating(A, "pay", 900., .004)

    def build(spread):
        coupons = h.legs.ibor_coupons(S, DATES[1:], "EUR", notional=900., index=Z,
                                   spread=spread, day_count="ACT/360")
        return t.float_float_swap(paid, h.Leg(coupons, "receive", "EUR").with_collar(cap=.009))

    with pytest.raises(h.PricingError):
        build(.001).npv(market())
    surface = h.vols.RateVolSurface([.25, 4.], [.25, 1.], [[.006]*2]*2, "normal")
    m = market().with_cap_vols("EUR", surface)
    fair = build(.001).float_float_report(m, reprice=True)["fair_spread"][1]
    assert fair > .004
    assert abs(build(fair).npv(m)) < 1e-8
