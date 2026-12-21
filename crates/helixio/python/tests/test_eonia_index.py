"""EONIA, historical: registered under its own code on its own conventions,
so EONIA quotes and fixings need not be read as ESTR."""

import datetime

import helixio as hlx

D = datetime.date


def test_eonia_is_a_registered_overnight_index():
    assert (hlx.IndexKind.Overnight, "EONIA", "EUR-EONIA") in hlx.Index.codes()


def test_an_overnight_strip_on_eonia_values_off_its_own_curve():
    val = D(2016, 2, 5)
    sch = hlx.dates.schedule(D(2016, 2, 9), D(2017, 2, 9), "1Y", hlx.Calendar("EUTA"))
    pays = sch.payment_dates(1, hlx.Calendar("EUTA"))
    strip = hlx.legs.overnight_coupons(
        sch, pays, "EUR", notional=1e6, index="EUR-EONIA", day_count="ACT/360",
        calendar="EUTA", index_day_count="ACT/360",
    )
    leg = hlx.Leg(strip, "receive", "EUR")

    def market(rate):
        return (
            hlx.MarketContext(val)
            .with_discount("EUR", hlx.curves.DiscountCurve.flat(val, 0.0))
            .with_projection("EUR-EONIA", hlx.curves.DiscountCurve.flat(val, rate))
        )

    assert leg.npv(market(-0.002)) < 0 < leg.npv(market(0.002))
