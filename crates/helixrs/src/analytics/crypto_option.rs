//! One crypto option position, from fills to its single expiry payment.
//! Replay in chronological order. An identical event ID and payload is a
//! no-op even after expiry. Conflicts fail before changing the position.

use crate::market::frame::{Column, Records};
use crate::{CryptoOption, CryptoOptionError, OptionSettlement, PositionFill};
use jiff::Timestamp;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Fill(PositionFill),
    Expiry {
        settlement: OptionSettlement,
        final_index: f64,
    },
}

#[derive(Clone, Debug)]
struct Cash {
    id: String,
    time: Timestamp,
    kind: &'static str,
    currency: String,
    amount: f64,
}

/// Signed cash receipts and remaining contracts for one option.
#[derive(Clone, Debug)]
pub struct CryptoOptionLedger {
    contract: CryptoOption,
    events: HashMap<String, Event>,
    cash: Vec<Cash>,
    quantity: f64,
    settled: bool,
}

impl CryptoOptionLedger {
    /// Start flat with no cash.
    pub fn new(contract: CryptoOption) -> Self {
        Self {
            contract,
            events: HashMap::new(),
            cash: Vec::new(),
            quantity: 0.0,
            settled: false,
        }
    }

    /// Signed contracts still exposed.
    pub fn quantity(&self) -> f64 {
        self.quantity
    }

    /// Signed value at a mark per underlying unit, zero once settled.
    pub fn value(&self, mark: f64) -> f64 {
        if self.quantity == 0.0 {
            0.0
        } else {
            self.contract.listed().notional(self.quantity, mark)
        }
    }

    /// Net receipts in one asset, equal to realised P&L when flat. No FX conversion.
    pub fn cash(&self, currency: &str) -> f64 {
        self.cash
            .iter()
            .filter(|c| c.currency == currency)
            .map(|c| c.amount)
            .sum()
    }

    fn duplicate(
        &self,
        id: &str,
        event: &Event,
        time: Timestamp,
    ) -> Result<bool, CryptoOptionError> {
        if id.trim().is_empty() {
            return Err(CryptoOptionError("event id must not be blank"));
        }
        if let Some(old) = self.events.get(id) {
            return if old == event {
                Ok(true)
            } else {
                Err(CryptoOptionError("conflicting event id"))
            };
        }
        if self.settled {
            return Err(CryptoOptionError("option already settled"));
        }
        if self.cash.last().is_some_and(|c| time < c.time) {
            return Err(CryptoOptionError("events must be chronological"));
        }
        Ok(false)
    }

    // Scale by the open holding so even very small new positions survive.
    fn offsets_holding(&self, change: f64) -> bool {
        (self.quantity + change).abs() <= 1e-12 * self.quantity.abs()
    }

    /// Book a buy (positive quantity, negative premium) or sale (the reverse).
    /// Price is per underlying unit. A positive total fee debits either side.
    ///
    /// # Errors
    /// Rejects late, conflicting or invalid fills.
    pub fn fill(
        &mut self,
        id: &str,
        time: Timestamp,
        quantity: f64,
        price: f64,
        fee: f64,
    ) -> Result<(), CryptoOptionError> {
        let event = Event::Fill(PositionFill {
            time,
            quantity,
            price,
            fee,
            base_fee: 0.0,
            reference_price: None,
            sequence: 0,
        });
        if self.duplicate(id, &event, time)? {
            return Ok(());
        }
        if time > self.contract.trading_cutoff() {
            return Err(CryptoOptionError("fill after trading cutoff"));
        }
        let premium = -self.contract.listed().notional(quantity, price);
        let size = self.quantity + quantity;
        if quantity == 0.0 || !size.is_finite() {
            return Err(CryptoOptionError(
                "fill requires nonzero quantity and finite position",
            ));
        }
        if price < 0.0 || !premium.is_finite() {
            return Err(CryptoOptionError(
                "premium must be finite and nonnegative per unit",
            ));
        }
        if !fee.is_finite() {
            return Err(CryptoOptionError("fee must be finite"));
        }
        for (kind, currency, amount) in [
            ("premium", self.contract.premium_currency(), premium),
            ("fee", self.contract.settlement_currency(), -fee),
        ] {
            self.cash.push(Cash {
                id: id.into(),
                time,
                kind,
                currency: currency.into(),
                amount,
            });
        }
        self.quantity = if self.offsets_holding(quantity) {
            0.0
        } else {
            size
        };
        self.events.insert(id.into(), event);
        Ok(())
    }

    /// Close the entire position at or after expiry. Quantity is the signed
    /// change, opposite to the holding. Even a worthless open option posts one row.
    /// A position already closed by fills rejects settlement and posts no row.
    ///
    /// # Errors
    /// Refuses early, partial or conflicting settlements and missing or invalid fixings.
    pub fn settle(
        &mut self,
        id: &str,
        time: Timestamp,
        quantity: f64,
        final_index: Option<f64>,
    ) -> Result<(), CryptoOptionError> {
        let listed = self.contract.listed();
        if time < listed.terms().expiry {
            return Err(CryptoOptionError("settlement before expiry"));
        }
        let fixing = final_index.ok_or(CryptoOptionError("missing final index"))?;
        if !fixing.is_finite() || fixing <= 0.0 {
            return Err(CryptoOptionError("final index must be finite and positive"));
        }
        let price = listed.undiscounted(fixing, 0.0, 0.0);
        let settlement = OptionSettlement {
            time,
            quantity,
            price,
        };
        let event = Event::Expiry {
            settlement,
            final_index: fixing,
        };
        if self.duplicate(id, &event, time)? {
            return Ok(());
        }
        // Permit summation roundoff (e.g. 0.1 + 0.2 vs 0.3), relative to
        // the open size only. Always pay the actual holding and clear it.
        if !quantity.is_finite() || quantity == 0.0 || !self.offsets_holding(quantity) {
            return Err(CryptoOptionError(
                "settlement must offset the whole holding",
            ));
        }
        let amount = self.value(settlement.price);
        if !amount.is_finite() {
            return Err(CryptoOptionError("settlement amount must be finite"));
        }
        self.cash.push(Cash {
            id: id.into(),
            time,
            kind: "settlement",
            currency: self.contract.settlement_currency().into(),
            amount,
        });
        self.quantity = 0.0;
        self.settled = true;
        self.events.insert(id.into(), event);
        Ok(())
    }

    /// Event id, time, kind, currency and signed amount for each cash movement.
    pub fn records(&self) -> Records {
        let text = |read: fn(&Cash) -> String| Column::Text(self.cash.iter().map(read).collect());
        Records::new(vec![
            ("id", text(|c| c.id.clone())),
            ("time", text(|c| c.time.to_string())),
            ("kind", text(|c| c.kind.into())),
            ("currency", text(|c| c.currency.clone())),
            (
                "amount",
                Column::Number(self.cash.iter().map(|c| c.amount).collect()),
            ),
        ])
    }
}
