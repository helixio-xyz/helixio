---
name: helixio-validate
description: Validate Helixio pricing, curves, conventions or AAD sensitivities using independent evidence and offline synthetic cases.
---

# Validate a numerical change

- Freeze synthetic terms, dates, calendars, compounding, day count, settlement,
  currency, units and sign. Identify the exact output and risk coordinate.
- Choose a closed form, direct cash-flow calculation or independent reference
  with recorded assumptions and version. Follow CONTRIBUTING.md for external
  comparisons. Python and Rust twins test parity within one engine.
- For curves reprice calibration inputs and report residuals by tenor. For
  risk compare AAD to (V(x+h) − V(x−h)) / (2h). Multiply by the reporting
  increment for change per bump. For quote risk recalibrate after each bump.
  Check absent rows, try half the step and flag discontinuities.
- Compare before rounding. Report reference, observed value, signed error,
  absolute and relative bounds with rationale and the command to reproduce.
  Use an absolute bound near zero. Investigate drift before changing tolerance.

For a synthetic flat-curve PR with matching twins only, record the missing
independent result and compute the cash-flow example in CONTRIBUTING.md.
If a test fails, preserve its failure and rerun the smallest case. If fixture
rights are unclear, withhold the fixture and generate original synthetic
inputs. List unresolved checks explicitly and leave validation incomplete.

## Exposure and collateral checks

- Net signed values within each scenario and date. Reproduce EE and ENE
  from weighted positive and negative parts. Include zeros in PFE.
- Reconcile calls in physical units and eligible value. Check settled,
  pending and frozen balances separately. Revalue frozen units using the
  closeout price and haircut. Count transfer fees once per call.
- For small baskets enumerate feasible lots and cover the remainder with
  fractional cash. Compare retained value and total projected cost. Equal
  costs can admit several valid deliveries.
- Isolate CVA with unit own survival and zero funding. For wrong-way risk
  compare against the weighted marginal survival curve on the same grid.
  With identical conditional curves the CVA change should vanish.
- For incremental risk compare every shock with a fresh full valuation.
  Include the base at both ends of a batch to catch state leaking across
  scenarios. Verify repriced counts separately from numerical agreement.
