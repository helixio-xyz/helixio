# Examples

Each Python file under `python/<group>/` has a Rust twin at
`rust/examples/<group>/` that walks the same numbered steps. Every example that needs
a dated market prices on one illustrative market, the close of Monday 2 November 2026,
held in [python/market](python/market/__init__.py) and its twin [rust/src/lib.rs](rust/src/lib.rs);
`calibration/sabr` works on one forward and one smile and needs none. An example adds
its own made-up data (a bond, a vol grid, a second curve) where the shared market holds
none. All quotes, fixings and index levels are synthetic. In these examples, “published” means available at the simulated close.

```sh
cd examples/python && python -m <group>.<stem>
cargo run -p helixio-examples --example <group>-<stem>
```

The product column names the instruments an example builds and values.
`MarketBond` is a lookup handle. Blank cells cover workflows or repeat
products introduced elsewhere.

## Rust forward differentiation

The [QAD example](../crates/helixrs/examples/qad_forward.rs) exercises the
Rust scalar API directly. Run `cargo run --locked -p helixrs --example qad_forward`
from the repository root and read the printed derivatives. The paired product examples below use higher-level APIs.

## Reproduce a result

With the matching Python extension installed, run these commands from the
repository root. Both programs should print USD 20 of stressed exposure
and an additional USD 0.60 of CVA.

```sh
(cd examples/python && python -m collateral.basket_stress)
cargo run --locked -p helixio-examples --example collateral-basket_stress
```

Some pairs cover several instruments. Use the numbered steps to compare
like quantities before rounding.

| Question | Example and check |
|---|---|
| Does changing CDS conventions move the curve? | In [credit/cds](python/credit/cds.py), keep the calibrated curve fixed. The no-bias, piecewise-forward calculation changes PV by USD 10.3554. |
| Which currency is the premium in? | Step 9 of [fx/fx_option](python/fx/fx_option.py) gives USD for the digital and Asian and GBP for the quanto. Step 10 estimates a separate arithmetic average. |
| How does early conversion change the calculation? | In [bonds/convertible_bond](python/bonds/convertible_bond.py), steps 1–5 decompose a maturity payoff. Steps 6–7 add exercise rights and compare tree grids. |
| Can the underlying swap be recovered? | In [rates/float_float_swaption](python/rates/float_float_swaption.py), subtract the payer price from the receiver price and compare with the forward basis swap. |
| How much does the event reduce the price? | In [bonds/catastrophe_bond](python/bonds/catastrophe_bond.py), compare with the plain bond, then sum the loss-adjusted payments. |

## Asset classes

### rates

| Example | Products | What it shows |
|---|---|---|
| [bermudan_swaption](python/rates/bermudan_swaption.py) · [rs](rust/examples/rates/bermudan_swaption.rs) | `BermudanSwaption` | SOFR Bermudan lattice, Gaussian integration, two-factor regression, first-exercise probabilities and a cancellable ratchet |
| [callable_swap](python/rates/callable_swap.py) · [rs](rust/examples/rates/callable_swap.rs) | `CallableSwap` | A cancellable SOFR swap on the Hull-White lattice, and when each side cancels |
| [cap_floor](python/rates/cap_floor.py) · [rs](rust/examples/rates/cap_floor.rs) | `InterestRateCapFloor` | Caps and floors on SOFR and EURIBOR |
| [cms_spread](python/rates/cms_spread.py) · [rs](rust/examples/rates/cms_spread.rs) |  | CMS spread coupons on 10Y less 2Y: the coupon, a spread option against correlation, and a floored leg |
| [cms_swap](python/rates/cms_swap.py) · [rs](rust/examples/rates/cms_swap.rs) | `CmsSwap` | A EUR CMS swap |
| [conventions](python/rates/conventions.py) · [rs](rust/examples/rates/conventions.rs) |  | USD, EUR and GBP rates conventions side by side |
| [cross_currency_swap](python/rates/cross_currency_swap.py) · [rs](rust/examples/rates/cross_currency_swap.rs) | `CrossCurrencySwap` | A EUR/USD cross-currency basis swap |
| [european_swaption](python/rates/european_swaption.py) · [rs](rust/examples/rates/european_swaption.rs) | `EuropeanSwaption` | A 1Y5Y SOFR European swaption |
| [float_float_swaption](python/rates/float_float_swaption.py) · [rs](rust/examples/rates/float_float_swaption.rs) | `FloatFloatSwaption` | A swaption on a EURIBOR 6M against 3M basis swap |
| [forward_starting_swap](python/rates/forward_starting_swap.py) · [rs](rust/examples/rates/forward_starting_swap.rs) |  | A USD SOFR 2Y2Y forward-starting swap |
| [fra](python/rates/fra.py) · [rs](rust/examples/rates/fra.rs) | `ForwardRateAgreement` | A EURIBOR 3M forward rate agreement |
| [interest_rate_swap](python/rates/interest_rate_swap.py) · [rs](rust/examples/rates/interest_rate_swap.rs) | `VanillaSwap` | A EURIBOR 3M interest rate swap |
| [money_market_deposit](python/rates/money_market_deposit.py) · [rs](rust/examples/rates/money_market_deposit.rs) | `MoneyMarket` | A USD money-market deposit |
| [non_deliverable_swaps](python/rates/non_deliverable_swaps.py) · [rs](rust/examples/rates/non_deliverable_swaps.rs) |  | Non-deliverable swaps in won and rupees |
| [overnight_indexed_swap](python/rates/overnight_indexed_swap.py) · [rs](rust/examples/rates/overnight_indexed_swap.rs) | `OvernightIndexedSwap` | A USD SOFR overnight indexed swap |
| [overnight_settlement](python/rates/overnight_settlement.py) · [rs](rust/examples/rates/overnight_settlement.rs) | `OvernightIndexedSwap` | How a SOFR swap's floating coupon settles: margin and rounding |
| [range_accrual](python/rates/range_accrual.py) · [rs](rust/examples/rates/range_accrual.rs) |  | A EURIBOR 3M range accrual coupon rebuilt from daily digitals, and a two-year leg with its fair coupon |
| [rate_futures](python/rates/rate_futures.py) · [rs](rust/examples/rates/rate_futures.rs) | `RateFuture` | Three-month SOFR futures |
| [rate_vol_surface](python/rates/rate_vol_surface.py) · [rs](rust/examples/rates/rate_vol_surface.rs) |  | Loading a rates vol grid |
| [scheduled_products](python/rates/scheduled_products.py) · [rs](rust/examples/rates/scheduled_products.rs) | `VanillaSwap`, `BermudanSwaption`, `StructuredNote`, `TenorBasisSwap` | Eight contracts on one explicit EUR payment schedule: stepped rates, exercise, grouped resets, indexed coupons, swap-rate notes, a float-float swap and a drawdown bond |
| [swap_carry_roll](python/rates/swap_carry_roll.py) · [rs](rust/examples/rates/swap_carry_roll.rs) |  | A 10k DV01 SOFR 5Y5Y receiver and its carry and roll to 3M |
| [tenor_basis_swap](python/rates/tenor_basis_swap.py) · [rs](rust/examples/rates/tenor_basis_swap.rs) | `TenorBasisSwap` | An €STR against EURIBOR 3M tenor basis swap |
| [zero_coupon_swap](python/rates/zero_coupon_swap.py) · [rs](rust/examples/rates/zero_coupon_swap.rs) | `ZeroCouponSwap` | A EURIBOR zero-coupon swap |

### fx

| Example | Products | What it shows |
|---|---|---|
| [fx_barrier_option](python/fx/fx_barrier_option.py) · [rs](rust/examples/fx/fx_barrier_option.rs) | `FxOption` | EUR/USD knock-out and knock-in barriers, a recorded exercise and a vanna-volga price |
| [fx_forward](python/fx/fx_forward.py) · [rs](rust/examples/fx/fx_forward.rs) | `FxForward` | An outright EUR/USD forward |
| [fx_option](python/fx/fx_option.py) · [rs](rust/examples/fx/fx_option.rs) | `FxOption`, `FxExotic` | EUR/USD vanilla, digital, geometric Asian and fixed-conversion quanto options |
| [fx_swap](python/fx/fx_swap.py) · [rs](rust/examples/fx/fx_swap.rs) | `FxSwap` | A spot-against-one-year EUR/USD FX swap |
| [fx_vol_surface](python/fx/fx_vol_surface.py) · [rs](rust/examples/fx/fx_vol_surface.rs) |  | The EUR/USD vol surface: smiles, deltas, strikes |
| [ndf](python/fx/ndf.py) · [rs](rust/examples/fx/ndf.rs) |  | A USD/INR non-deliverable forward |
| [ndo](python/fx/ndo.py) · [rs](rust/examples/fx/ndo.rs) |  | A USD/INR non-deliverable option |
| [straddle_and_strangle](python/fx/straddle_and_strangle.py) · [rs](rust/examples/fx/straddle_and_strangle.rs) | `Straddle` | An ATM straddle and a 25-delta strangle on EUR/USD |

### bonds

| Example | Products | What it shows |
|---|---|---|
| [amortising_bond](python/bonds/amortising_bond.py) · [rs](rust/examples/bonds/amortising_bond.rs) |  | A sinking-fund bond beside its bullet twin: face by date, shorter life and price per current face |
| [asset_swap](python/bonds/asset_swap.py) · [rs](rust/examples/bonds/asset_swap.rs) | `AssetSwap`, `CrossCurrencyAssetSwap` | An asset swap: a fixed bond quoted as a floating spread |
| [bond_future](python/bonds/bond_future.py) · [rs](rust/examples/bonds/bond_future.rs) | `BondFuturePosition` | A Treasury note future: factors, basket, CTD |
| [bond_future_option](python/bonds/bond_future_option.py) · [rs](rust/examples/bonds/bond_future_option.rs) | `BondFutureOption` | An option on the 10-year note future |
| [bond_handle](python/bonds/bond_handle.py) · [rs](rust/examples/bonds/bond_handle.rs) | `MarketBond` | A bond by identifier: the market fetches its static and price and reads its yield, z-spread, DV01 and call yields |
| [bond_option](python/bonds/bond_option.py) · [rs](rust/examples/bonds/bond_option.rs) | `BondOption` | A European option on a Treasury-style note |
| [bond_quote](python/bonds/bond_quote.py) · [rs](rust/examples/bonds/bond_quote.rs) |  | A bond's closing quote held on the market: the price is the input, the spread derived |
| [callable_bond](python/bonds/callable_bond.py) · [rs](rust/examples/bonds/callable_bond.rs) | `CallableBond` | A callable corporate bond: the issuer's option |
| [catastrophe_bond](python/bonds/catastrophe_bond.py) · [rs](rust/examples/bonds/catastrophe_bond.rs) | `CatastropheBond` | A catastrophe bond: coupons and principal at risk to one event |
| [convertible_bond](python/bonds/convertible_bond.py) · [rs](rust/examples/bonds/convertible_bond.rs) | `ConvertibleBond`, `LatticeConvertible` | Maturity conversion and a credit-sensitive tree with issuer and holder rights |
| [fixed_rate_bond](python/bonds/fixed_rate_bond.py) · [rs](rust/examples/bonds/fixed_rate_bond.rs) |  | A ten-year US Treasury-style note |
| [floating_rate_note](python/bonds/floating_rate_note.py) · [rs](rust/examples/bonds/floating_rate_note.rs) | `FloatingRateNote` | A EURIBOR floating-rate note |
| [inflation_linked_bond](python/bonds/inflation_linked_bond.py) · [rs](rust/examples/bonds/inflation_linked_bond.rs) | `InflationLinkedBond` | A CPI-linked bond, on simulated US CPI-U levels |
| [linker_street_conventions](python/bonds/linker_street_conventions.py) · [rs](rust/examples/bonds/linker_street_conventions.rs) | `InflationLinkedBond` | UK, Australian and Brazilian linker prices from one real yield, each rebuilt by hand |
| [mortgage_pool](python/bonds/mortgage_pool.py) · [rs](rust/examples/bonds/mortgage_pool.rs) | `MortgagePool` | Principal, weighted-average life, refinancing OAS and SIFMA clean price |
| [pik_bond](python/bonds/pik_bond.py) · [rs](rust/examples/bonds/pik_bond.rs) | `PaymentInKindBond` | A payment-in-kind bond: coupons paid in more bond |
| [repack_note](python/bonds/repack_note.py) · [rs](rust/examples/bonds/repack_note.rs) | `RepackNote` | A single-asset repack note: an SPV, a bond, a swap, and the gap |
| [spread_measures](python/bonds/spread_measures.py) · [rs](rust/examples/bonds/spread_measures.rs) |  | A corporate bond quote, read as cash, yield and spreads |
| [structured_note](python/bonds/structured_note.py) · [rs](rust/examples/bonds/structured_note.rs) | `StructuredNote` | A bank's EURIBOR-linked note: coupons, face, issuer |
| [zero_coupon_bond](python/bonds/zero_coupon_bond.py) · [rs](rust/examples/bonds/zero_coupon_bond.rs) | `ZeroCouponBond` | A zero-coupon bill: one payment, several yields |

### inflation

| Example | Products | What it shows |
|---|---|---|
| [inflation_caps_and_floors](python/inflation/inflation_caps_and_floors.py) · [rs](rust/examples/inflation/inflation_caps_and_floors.rs) | `YoyInflationCapFloor`, `ZeroCouponInflationCapFloor` | US CPI inflation caps and floors, zero-coupon and year-on-year |
| [yoy_inflation_swap](python/inflation/yoy_inflation_swap.py) · [rs](rust/examples/inflation/yoy_inflation_swap.rs) | `YoyInflationSwap` | A US CPI year-on-year inflation swap |
| [zero_coupon_inflation_swap](python/inflation/zero_coupon_inflation_swap.py) · [rs](rust/examples/inflation/zero_coupon_inflation_swap.rs) | `ZeroCouponInflationSwap` | A US CPI zero-coupon inflation swap, priced from breakeven quotes |

### credit

| Example | Products | What it shows |
|---|---|---|
| [base_correlation](python/credit/base_correlation.py) · [rs](rust/examples/credit/base_correlation.rs) | `CdoTranche` | Base correlation calibrated from tranche quotes, a bespoke tranche and the index skew |
| [cdo_tranche](python/credit/cdo_tranche.py) · [rs](rust/examples/credit/cdo_tranche.rs) | `CdoTranche` | A synthetic CDO tranche on a credit index |
| [cds](python/credit/cds.py) · [rs](rust/examples/credit/cds.rs) | `CreditDefaultSwap`, `ConfiguredCds` | A single-name credit default swap, marked from par spreads |
| [cds_option](python/credit/cds_option.py) · [rs](rust/examples/credit/cds_option.rs) | `CreditDefaultSwapOption` | Payer and receiver options, implied volatility and spot CDS jump-to-default |
| [credit_linked_note](python/credit/credit_linked_note.py) · [rs](rust/examples/credit/credit_linked_note.rs) | `CreditLinkedNote` | A credit-linked note: a bond that carries a name's default risk |
| [credit_linked_swap](python/credit/credit_linked_swap.py) · [rs](rust/examples/credit/credit_linked_swap.rs) | `CreditLinkedSwap` | A credit-linked swap: legs whose cash depends on a name surviving |
| [index_cds](python/credit/index_cds.py) · [rs](rust/examples/credit/index_cds.rs) | `IndexCreditDefaultSwap` | An index credit default swap: protection on a whole basket of names |
| [nth_to_default](python/credit/nth_to_default.py) · [rs](rust/examples/credit/nth_to_default.rs) | `NthToDefaultSwap` | An nth-to-default basket: protection on the first, second... default |

### equity

| Example | Products | What it shows |
|---|---|---|
| [basket_option](python/equity/basket_option.py) · [rs](rust/examples/equity/basket_option.rs) | `BasketOption` | Joint European payoffs on two USD prices |
| [equity_option](python/equity/equity_option.py) · [rs](rust/examples/equity/equity_option.rs) | `EquityOption` | Single-stock options on a fictional share |
| [equity_total_return_swap](python/equity/equity_total_return_swap.py) · [rs](rust/examples/equity/equity_total_return_swap.rs) | `EquityTotalReturnSwap` | Equity total return swaps, on one name and on a basket |

### financing

| Example | Products | What it shows |
|---|---|---|
| [bond_basket_trs](python/financing/bond_basket_trs.py) · [rs](rust/examples/financing/bond_basket_trs.rs) | `BondTotalReturnSwap` | A total return swap on three bonds, worth the weighted sum of the single-bond swaps |
| [bond_forward](python/financing/bond_forward.py) · [rs](rust/examples/financing/bond_forward.rs) | `BondForward` | A bond forward: a bond bought today for delivery later, financed by repo |
| [bond_trs](python/financing/bond_trs.py) · [rs](rust/examples/financing/bond_trs.rs) | `BondTotalReturnSwap` | A bond total return swap: a bond's return for a funding leg |
| [fee](python/financing/fee.py) · [rs](rust/examples/financing/fee.rs) | `Fee` | A standalone fee: one known amount on one date |
| [loan](python/financing/loan.py) · [rs](rust/examples/financing/loan.rs) | `MoneyMarket`, `CreditLinkedMoneyMarket`, `CallableMoneyMarket` | A term loan, fixed and floating, amortising, credit-risky and callable |
| [repo](python/financing/repo.py) · [rs](rust/examples/financing/repo.rs) | `Repo`, `OpenRepo` | A repo: cash borrowed against a bond, its haircut, term and open |
| [securities_loan](python/financing/securities_loan.py) · [rs](rust/examples/financing/securities_loan.rs) | `SecuritiesLoan` | A bond lent for a fee: the fee rebuilt by hand, paid monthly, and against cash at a rebate |
| [tri_party_repo](python/financing/tri_party_repo.py) · [rs](rust/examples/financing/tri_party_repo.rs) | `TriPartyRepo` | A tri-party repo: cash against a basket of bonds, each with its own haircut |

## Features

### foundations

| Example | Products | What it shows |
|---|---|---|
| [calendars](python/foundations/calendars.py) · [rs](rust/examples/foundations/calendars.rs) |  | Business-day calendars around the 2 November 2026 close |
| [dates_and_periods](python/foundations/dates_and_periods.py) · [rs](rust/examples/foundations/dates_and_periods.rs) |  | Tenors, month arithmetic, and the dates a market names rather than counts |
| [day_counts](python/foundations/day_counts.py) · [rs](rust/examples/foundations/day_counts.rs) |  | Day counts: one coupon period under every convention, rebuilt by hand |
| [errors_and_vocabularies](python/foundations/errors_and_vocabularies.py) · [rs](rust/examples/foundations/errors_and_vocabularies.rs) |  | Closed vocabularies, refused inputs, and the error each layer raises |
| [indices_and_fixings](python/foundations/indices_and_fixings.py) · [rs](rust/examples/foundations/indices_and_fixings.rs) |  | Indices and fixings: what a floating rate is, and what a market must hold of it |
| [schedules](python/foundations/schedules.py) · [rs](rust/examples/foundations/schedules.rs) |  | Schedules: the accrual grid every coupon sits on |
| [templates_and_builders](python/foundations/templates_and_builders.py) · [rs](rust/examples/foundations/templates_and_builders.rs) |  | Templates and builders: from a registry code to a booked trade |
| [the_dated_market](python/foundations/the_dated_market.py) · [rs](rust/examples/foundations/the_dated_market.rs) |  | The dated market: quote sheets, recipes, dates, a data source, a book |

### curves

| Example | Products | What it shows |
|---|---|---|
| [curve_helpers](python/curves/curve_helpers.py) · [rs](rust/examples/curves/curve_helpers.rs) |  | Curve helpers: three sets of calibration instruments a rates desk builds by hand |
| [curve_pin](python/curves/curve_pin.py) · [rs](rust/examples/curves/curve_pin.rs) | `CurvePin` | Pin a curve node past the last quote, where no swap reaches |
| [discount_curves](python/curves/discount_curves.py) · [rs](rust/examples/curves/discount_curves.rs) |  | Discounts, interpolation and ultimate-forward sensitivity of a 60-year zero |
| [fx_and_basis_recipes](python/curves/fx_and_basis_recipes.py) · [rs](rust/examples/curves/fx_and_basis_recipes.rs) | `FxSwap`, `CrossCurrencySwap` | A market from recipes: discount curves, FX spot, FX swaps and the cross-currency basis |
| [inflation_curves](python/curves/inflation_curves.py) · [rs](rust/examples/curves/inflation_curves.rs) |  | An inflation curve: a price index's level by date, anchored on the last published print |
| [parametric_and_step_curves](python/curves/parametric_and_step_curves.py) · [rs](rust/examples/curves/parametric_and_step_curves.rs) |  | Two curves that are not interpolated through quotes: a parametric curve fitted to a bond universe, and a step curve that moves on policy dates |
| [recipe_helpers](python/curves/recipe_helpers.py) · [rs](rust/examples/curves/recipe_helpers.rs) | `FxSwap`, `CrossCurrencySwap`, `FxForward` | Every helper a recipe builds from: deposits, policy swaps, futures, swaps, own strips, FX swaps, basis, fixed-float, NDFs, triangulation and a desk's window |
| [spread_and_repo_curves](python/curves/spread_and_repo_curves.py) · [rs](rust/examples/curves/spread_and_repo_curves.rs) |  | Spread curves: what an issuer's discounting adds over its currency's curve, and what a repo trade's financing adds over the overnight curve |
| [survival_curves](python/curves/survival_curves.py) · [rs](rust/examples/curves/survival_curves.rs) |  | A survival curve: the probability an issuer has not defaulted by a date |

### calibration

| Example | Products | What it shows |
|---|---|---|
| [bootstrapping](python/calibration/bootstrapping.py) · [rs](rust/examples/calibration/bootstrapping.rs) |  | Bootstrapping curves from par quotes and custom calibration instruments |
| [credit_and_inflation](python/calibration/credit_and_inflation.py) · [rs](rust/examples/calibration/credit_and_inflation.rs) |  | A credit curve from par spreads, and an inflation curve from breakevens |
| [hull_white](python/calibration/hull_white.py) · [rs](rust/examples/calibration/hull_white.rs) |  | Hull-White calibrated to the swaptions a callable bond implies, then pinned in the market |
| [hull_white_joint](python/calibration/hull_white_joint.py) · [rs](rust/examples/calibration/hull_white_joint.rs) |  | Hull-White's mean reversion and volatility fitted together to a strip of swaption quotes, beside the same strip fitted with mean reversion held fixed |
| [joint_and_cross_currency](python/calibration/joint_and_cross_currency.py) · [rs](rust/examples/calibration/joint_and_cross_currency.rs) |  | Curves solved together, and a currency's curve under another's collateral |
| [sabr](python/calibration/sabr.py) · [rs](rust/examples/calibration/sabr.rs) |  | SABR: a smile from four parameters, and the parameters from a smile |
| [the_jacobian](python/calibration/the_jacobian.py) · [rs](rust/examples/calibration/the_jacobian.rs) |  | The Jacobian of a calibration: how each pillar moves with each quote |

### cashflows

| Example | Products | What it shows |
|---|---|---|
| [cashflow_records_and_pricing_seam](python/cashflows/cashflow_records_and_pricing_seam.py) · [rs](rust/examples/cashflows/cashflow_records_and_pricing_seam.rs) |  | Cashflow records and the pricing seam: the rows behind a value, and the prints behind the rows |
| [cms_coupons](python/cashflows/cms_coupons.py) · [rs](rust/examples/cashflows/cms_coupons.rs) |  | CMS coupons: a coupon that pays a swap rate |
| [coupon_options](python/cashflows/coupon_options.py) · [rs](rust/examples/cashflows/coupon_options.rs) |  | Caps, floors, collars and digitals on a leg's EURIBOR coupons |
| [inflation_coupons](python/cashflows/inflation_coupons.py) · [rs](rust/examples/cashflows/inflation_coupons.rs) |  | Inflation coupons: year-on-year, CPI-indexed, and an indexed redemption |
| [legs_and_coupons](python/cashflows/legs_and_coupons.py) · [rs](rust/examples/cashflows/legs_and_coupons.rs) |  | From a schedule to two legs, with every fixed coupon checked by hand |
| [multi_reset_coupons](python/cashflows/multi_reset_coupons.py) · [rs](rust/examples/cashflows/multi_reset_coupons.rs) |  | A multi-reset coupon: several EURIBOR fixings, one payment |

### collateral

| Example | Products | What it shows |
|---|---|---|
| [basket_stress](python/collateral/basket_stress.py) · [rs](rust/examples/collateral/basket_stress.rs) |  | Audit a whole-lot collateral ledger and isolate the CVA impact of wrong-way risk |
| [counterparty_csa](python/collateral/counterparty_csa.py) · [rs](rust/examples/collateral/counterparty_csa.rs) |  | A counterparty's CSA decides which curve discounts a trade |
| [cross_currency_csa](python/collateral/cross_currency_csa.py) · [rs](rust/examples/collateral/cross_currency_csa.rs) | `CrossCurrencySwap` | A TRY/USD cross-currency swap under a USD and a EUR CSA |
| [csa_discounting](python/collateral/csa_discounting.py) · [rs](rust/examples/collateral/csa_discounting.rs) |  | A CSA named by the currency it posts, and what it does to a USD swap |
| [swap_credit_adjustments](python/collateral/swap_credit_adjustments.py) · [rs](rust/examples/collateral/swap_credit_adjustments.rs) |  | CVA and DVA of one uncollateralised SOFR swap from payer and receiver swaptions |

### workflows

| Example | Products | What it shows |
|---|---|---|
| [accrue_perpetual_funding](python/workflows/accrue_perpetual_funding.py) · [rs](rust/examples/workflows/accrue_perpetual_funding.rs) |  | Work out a perpetual's funding rate and what a position that trades is paid, and put it in the intraday P&L |
| [book_trades_from_fpml](python/workflows/book_trades_from_fpml.py) · [rs](rust/examples/workflows/book_trades_from_fpml.rs) |  | Book trades from FpML confirmations, and value what was booked |
| [book_with_a_csa_counterparty](python/workflows/book_with_a_csa_counterparty.py) · [rs](rust/examples/workflows/book_with_a_csa_counterparty.rs) |  | Book a USD swap facing a counterparty whose CSA posts EUR collateral |
| [book_crypto_option](python/workflows/book_crypto_option.py) · [rs](rust/examples/workflows/book_crypto_option.rs) |  | Book premium and fees and settle a European crypto option once |
| [price_settlement_window](python/workflows/price_settlement_window.py) · [rs](rust/examples/workflows/price_settlement_window.rs) |  | Compare the blended mark and conditional TWAP value and settle on the official index |
| [explain_intraday_option_pnl](python/workflows/explain_intraday_option_pnl.py) · [rs](rust/examples/workflows/explain_intraday_option_pnl.rs) |  | Explain the P&L of an option through its last day: Greeks to an exact expiry time, then one cash settlement |
| [explain_intraday_perpetual_pnl](python/workflows/explain_intraday_perpetual_pnl.py) · [rs](rust/examples/workflows/explain_intraday_perpetual_pnl.rs) |  | Explain the P&L of perpetual futures between two UTC times when positions change in between |
| [explain_intraday_spot_pnl](python/workflows/explain_intraday_spot_pnl.py) · [rs](rust/examples/workflows/explain_intraday_spot_pnl.rs) |  | Explain the P&L of a spot holding between two UTC times through a fee in the asset bought and a transfer |
| [hedge_option_package](python/workflows/hedge_option_package.py) · [rs](rust/examples/workflows/hedge_option_package.rs) |  | Hedge an option package with a perpetual through expiry: P&L by cause, the margin of each hedge trade and one close |
| [explain_account_margin](python/workflows/explain_account_margin.py) · [rs](rust/examples/workflows/explain_account_margin.rs) |  | Margin a hedged and an unhedged account under the manager in force, and explain the difference between them and from a dated snapshot. See [how rows and rules are read](../docs/account-margin.md) |
| [fit_listed_vols](python/workflows/fit_listed_vols.py) · [rs](rust/examples/workflows/fit_listed_vols.rs) |  | Fit SVI and SSVI surfaces to a crypto option chain, move spot with the smile held by strike or by delta, and read Greeks an hour before expiry |
| [read_price_probabilities](python/workflows/read_price_probabilities.py) · [rs](rust/examples/workflows/read_price_probabilities.rs) |  | Clean one expiry's bids and asks, infer the forward, and read the chance a share ends below or above a price, with the data for a smile and a probability chart |
| [export_vol_chart_data](python/workflows/export_vol_chart_data.py) · [rs](rust/examples/workflows/export_vol_chart_data.rs) |  | Export the data of smile, surface, term structure, fan and probability charts as tables that read into polars or pandas |
| [margin_an_account_with_open_orders](python/workflows/margin_an_account_with_open_orders.py) · [rs](rust/examples/workflows/margin_an_account_with_open_orders.rs) |  | Standard margin of mixed collateral, a perpetual, options and open orders: each contribution, the funds and room left, and the charges on initial margin only |
| [map_liquidation_and_close_part](python/workflows/map_liquidation_and_close_part.py) · [rs](rust/examples/workflows/map_liquidation_and_close_part.rs) |  | How far an account is from a maintenance breach under spot, volatility and collateral moves, and whether closing part of it restores coverage |
| [mark_a_daily_close](python/workflows/mark_a_daily_close.py) · [rs](rust/examples/workflows/mark_a_daily_close.rs) |  | Mark a daily close: value a book, keep what failed, roll to the next day |
| [predict_and_reconcile_pnl](python/workflows/predict_and_reconcile_pnl.py) · [rs](rust/examples/workflows/predict_and_reconcile_pnl.rs) |  | Predict a book's P&L between two marks from its risk, and reconcile it by axis against the explain: own gamma, cross gamma and residual |
| [qad_cash_flow](python/workflows/qad_cash_flow.py) · [rs](rust/examples/workflows/qad_cash_flow.rs) |  | Differentiate a discounted cash flow with respect to its rate and amount |
| [reconcile_perpetual_subaccount](python/workflows/reconcile_perpetual_subaccount.py) · [rs](rust/examples/workflows/reconcile_perpetual_subaccount.rs) |  | Take perpetual trades from the contract definitions in force to a venue's subaccount statement, with funding, prices and P&L kept apart. See the [events that apply](../docs/perpetual-events.md) |
| [reconstruct_perpetual_marks](python/workflows/reconstruct_perpetual_marks.py) · [rs](rust/examples/workflows/reconstruct_perpetual_marks.rs) |  | Impact prices from an order book, and a perpetual's mark rebuilt from its observations, with its band edges and a reference series |
| [refresh_a_moved_market](python/workflows/refresh_a_moved_market.py) · [rs](rust/examples/workflows/refresh_a_moved_market.rs) |  | Refresh a market after its data source's marks move, directly and through the book or portfolio that carries it |
| [replay_intraday_fixings](python/workflows/replay_intraday_fixings.py) · [rs](rust/examples/workflows/replay_intraday_fixings.rs) |  | Replay an index before and after a correction across midnight UTC |
| [replay_perpetual_ledger](python/workflows/replay_perpetual_ledger.py) · [rs](rust/examples/workflows/replay_perpetual_ledger.rs) |  | Replay a perpetual's trades and settlements into its cash, average entry and last settlement price |
| [report_a_books_risk](python/workflows/report_a_books_risk.py) · [rs](rust/examples/workflows/report_a_books_risk.rs) |  | Report a book's risk: value, DV01, par DV01 and the par ladder in one call |
| [settle_perpetuals_in_other_assets](python/workflows/settle_perpetuals_in_other_assets.py) · [rs](rust/examples/workflows/settle_perpetuals_in_other_assets.rs) |  | Hold inverse and quanto perpetuals, paid in the coin or in a third asset, and hedge a coin holding with one |
| [slice_a_portfolio_by_desk](python/workflows/slice_a_portfolio_by_desk.py) · [rs](rust/examples/workflows/slice_a_portfolio_by_desk.rs) |  | Slice a portfolio by desk: books with metadata, risk and P&L by group |
| [sofr_desk_day](python/workflows/sofr_desk_day.py) · [rs](rust/examples/workflows/sofr_desk_day.rs) |  | A USD SOFR desk's day |
| [stress_portfolio_margin](python/workflows/stress_portfolio_margin.py) · [rs](rust/examples/workflows/stress_portfolio_margin.rs) |  | Margin options, a perpetual and collateral together: the worst of a grid of joint shocks, hedged and unhedged, and stresses beside it |
