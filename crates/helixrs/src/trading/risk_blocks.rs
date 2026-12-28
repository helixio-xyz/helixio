//! A large book's risk pass, split into blocks.
//!
//! One recording of a whole book is one tape as long as the book, swept on
//! one thread. Past [`RISK_BLOCK`] trades the book is cut into consecutive
//! blocks of exactly that many (the last one shorter), and a trade valued on
//! a lattice, whose recording is hundreds of swaps', ends a block sooner by
//! [`workload::recording_blocks`]. Each block is a
//! risk pass of its own: lift, record, seed, sweep, read the adjoints back
//! dense. The value is the trades' amounts folded in booking order, and the
//! risk vector is the blocks' adjoints added in block order and labelled
//! once.
//!
//! The blocks are a function of the book and the date alone, so the arithmetic is the
//! same whether one thread runs them or eighteen: threads decide where a
//! block runs, never what it computes or the order its result is added in.
//! Two machines with different core counts return the same bits.
//!
//! Against the single-tape pass the value is unchanged to the bit, because
//! the same per-trade amounts are folded in the same order. A derivative is
//! the same sum of per-trade contributions, added block by block rather than
//! walked back through one recording, so it agrees to rounding and not to
//! the bit.

use super::workload::{self, Block, Recording};
use super::{Book, with_warm_tape};
use crate::market::risk::{RiskError, RiskVector};
use crate::market::store::MarketContext;
use crate::qad::{Adjoint, Tape};
use crate::statics::money::Currency;

/// How many trades one block of a split risk pass holds, and so the largest
/// book risked on a single tape.
///
/// **Part of the numbers.** A book past this size has its derivatives summed
/// block by block, so moving this constant moves the last bits of every
/// larger book's risk; it is changed as a release note, not as a tuning.
///
/// The size is chosen by measurement, on a DV01 report over books of 1,500
/// to 200,000 swaps on one curve with block sizes from 64 to 4,096. Past
/// 50,000 trades the size barely matters: every core is busy at any of
/// them. Below that a smaller block wins because a mid-sized book then has
/// enough blocks to use the cores it is offered — at 1,024 a 2,000-trade
/// book is two blocks on two threads. 256 takes most of that gain and still
/// leaves a block's work an order of magnitude above a thread's start and a
/// market's lift; 64 and 128 measure within noise of it and pay that
/// per-block overhead four and two times as often on a market with more to
/// lift. Run on one thread, the blocks cost about 2% over a single
/// recording of the whole book.
pub(crate) const RISK_BLOCK: usize = 256;

/// The most a worker's tape keeps between blocks. A larger one, left by a
/// long-dated lattice, is dropped rather than held while other workers record.
const KEPT_TAPE_BYTES: usize = 256 << 20;

/// One block's result: each trade's amount in the reporting currency, in
/// booking order, and the adjoint of every lifted parameter.
type BlockRisk = (Vec<f64>, Vec<f64>);

impl Book {
    /// The book's value and risk vector from a pass split into blocks of
    /// at most [`RISK_BLOCK`] trades, on `workers` threads — what the machine offers,
    /// at most one per block, where `None`.
    ///
    /// The result does not depend on `workers`.
    ///
    /// # Errors
    /// The earliest failing trade's, in booking order; otherwise the
    /// read-back's.
    ///
    /// # Panics
    /// If another recording is already open on the calling thread.
    pub(crate) fn risk_in_blocks(
        &self,
        market: &MarketContext,
        workers: Option<usize>,
    ) -> Result<(f64, RiskVector), RiskError> {
        let Some(reporting) = self.reporting_currency()? else {
            return Ok((0.0, RiskVector::new(Vec::new())));
        };
        let keys = self.kept_keys();
        let blocks = self.risk_spans(market);
        let results = Self::over_blocks(&blocks, workers, |span, tape, _| {
            Self::scheduled_block(
                &self.trades[span.clone()],
                keys.map(|of| &of[span]),
                market,
                reporting,
                tape,
            )
        })?;

        // In block order: the value as the serial fold of every trade's
        // amount, the adjoints added a block at a time.
        let mut value = 0.0;
        let mut adjoints: Vec<f64> = Vec::new();
        for (amounts, block_adjoints) in results {
            for amount in amounts {
                value += amount;
            }
            if adjoints.is_empty() {
                adjoints = block_adjoints;
            } else {
                for (sum, adjoint) in adjoints.iter_mut().zip(block_adjoints) {
                    *sum += adjoint;
                }
            }
        }
        Ok((value, market.risk_vector(|at| adjoints[at])))
    }

    /// The blocks a risk pass of this book on `market` is cut into.
    pub(super) fn risk_spans(&self, market: &MarketContext) -> Vec<Block> {
        workload::recording_blocks(&self.trades, RISK_BLOCK, market.as_of())
    }

    /// `run` over every block, each on the tape and the adjoint buffer of the
    /// worker that claims it: `workers` threads, or what the machine offers,
    /// at most one per block. The calling thread takes a share on its warm
    /// tape; each other worker records on a tape of its own, grown by its
    /// first block and reused for the rest.
    fn over_blocks<T: Send>(
        blocks: &[Block],
        workers: Option<usize>,
        run: impl Fn(std::ops::Range<usize>, &mut Tape<f64>, &mut Vec<f64>) -> Result<T, RiskError>
        + Sync,
    ) -> Result<Vec<T>, RiskError> {
        let workers = workers
            .unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
            })
            .clamp(1, blocks.len().max(1));
        let recording = Recording::default();
        let one = |tape: &mut Tape<f64>, derivs: &mut Vec<f64>, at: usize| {
            let block = &blocks[at];
            let _admitted = recording.admit(block);
            if let Some(sized) = block.tape()
                && sized.memory_bytes() > tape.memory_bytes()
            {
                *tape = sized;
            }
            let result = run(block.span.clone(), tape, derivs);
            if tape.memory_bytes() > KEPT_TAPE_BYTES {
                *tape = Tape::empty();
                *derivs = Vec::new();
            }
            result
        };
        with_warm_tape(|tape| {
            // The caller's tape is borrowed and every other worker's is its
            // own, so a state is the tape by either handle.
            enum Held<'a> {
                Warm(&'a mut Tape<f64>),
                Own(Box<Tape<f64>>),
            }
            workload::in_order(
                blocks.len(),
                workers,
                &mut (Held::Warm(tape), Vec::new()),
                || (Held::Own(Box::default()), Vec::new()),
                |(held, derivs), at| {
                    let tape = match held {
                        Held::Warm(tape) => tape,
                        Held::Own(tape) => &mut **tape,
                    };
                    one(tape, derivs, at)
                },
            )
        })
    }

    /// What `read` makes of each trade's own value and risk vector in
    /// `reporting`, in booking order: the value and vector a book holding
    /// that trade alone returns from its risk pass, without a pass per trade.
    ///
    /// The trades are recorded a block of at most [`RISK_BLOCK`] at a time, each
    /// trade's amount a variable of its own, and the one recording is swept
    /// once per trade from that variable. A sweep reaches only what its
    /// trade read, in the order the trade recorded it, so a trade's
    /// derivatives are those of its own recording, bit for bit; the market
    /// is lifted, registered and resolved once per block rather than once
    /// per trade. The blocks run on as many threads as the machine offers,
    /// at most one per block, and a trade's result does not depend on which.
    ///
    /// # Errors
    /// A failing trade's, or the read-back's, or `read`'s: the earliest
    /// block's that failed.
    ///
    /// # Panics
    /// If another recording is already open on the calling thread.
    pub(crate) fn risk_by_trade<T: Send>(
        &self,
        market: &MarketContext,
        reporting: Currency,
        read: impl Fn(f64, &RiskVector) -> Result<T, RiskError> + Sync,
    ) -> Result<Vec<T>, RiskError> {
        self.risk_by_group(market, reporting, None, read)
    }

    /// One seed per consecutive group with a common invalidation set. Each
    /// block ends a group even if the next block starts with the same key.
    pub(super) fn risk_by_group<T: Send>(
        &self,
        market: &MarketContext,
        reporting: Currency,
        ends: Option<&[bool]>,
        read: impl Fn(f64, &RiskVector) -> Result<T, RiskError> + Sync,
    ) -> Result<Vec<T>, RiskError> {
        let keys = self.kept_keys();
        let each = Self::over_blocks(&self.risk_spans(market), None, |span, tape, derivs| {
            Self::risk_block_by_trade(
                (&self.trades[span.clone()], ends.map(|e| &e[span.clone()])),
                keys.map(|of| &of[span]),
                market,
                reporting,
                tape,
                derivs,
                &read,
            )
        })?;
        Ok(each.into_iter().flatten().collect())
    }

    /// One block of [`risk_by_trade`](Self::risk_by_trade): `trades`
    /// recorded once on `tape`, then swept once per trade into `derivs`.
    fn risk_block_by_trade<T>(
        (trades, ends): (&[super::Trade], Option<&[bool]>),
        keys: Option<&[u32]>,
        market: &MarketContext,
        reporting: Currency,
        tape: &mut Tape<f64>,
        derivs: &mut Vec<f64>,
        read: &impl Fn(f64, &RiskVector) -> Result<T, RiskError>,
    ) -> Result<Vec<T>, RiskError> {
        let mut lifted = market.lift::<Adjoint<f64>>();
        let _recording = tape.record();
        lifted.register(tape);
        // A variable above every parameter and below every trade: the floor
        // the sweeps' segments stand on.
        let mut floor = Adjoint::<f64>::from(0.0);
        Adjoint::ensure_recorded_all(std::slice::from_mut(&mut floor), tape);
        let view = market.view(&lifted)?;
        let mut amounts = Vec::with_capacity(trades.len());
        let mut tops = Vec::with_capacity(trades.len() + 1);
        tops.push(slot(&floor));
        // Each converted trade reads its own rate, after its own valuation:
        // a rate shared from an earlier trade would sit below this trade on
        // the tape, and its sweep would add the two in the other order.
        let mut own = Adjoint::<f64>::from(0.0);
        let mut trade = 0;
        Self::value_trades_converting::<_, false>(trades, keys, &view, reporting, |amount| {
            own += amount;
            trade += 1;
            if trade == trades.len() || ends.is_none_or(|end| end[trade - 1]) {
                Adjoint::ensure_recorded_all(std::slice::from_mut(&mut own), tape);
                amounts.push(own.value());
                tops.push(slot(&own));
                own = Adjoint::<f64>::from(0.0);
            }
        })?;
        let slots = view.adjoint_slots()?;
        derivs.clear();
        derivs.resize(tape.variable_count() as usize, 0.0);
        let mut reached: Vec<usize> = Vec::new();
        let mut each = Vec::with_capacity(trades.len());
        for (i, amount) in amounts.into_iter().enumerate() {
            let top = tops[i + 1];
            derivs[top] = 1.0;
            tape.sweep_from_reached(top, derivs, &tops[..=i], &mut reached);
            let vector = market.risk_vector(|at| derivs[slots[at]]);
            // Zero again everything the sweep wrote: the parameters, the
            // trade's own segment, and each earlier one reached.
            derivs[..=tops[0]].fill(0.0);
            derivs[tops[i] + 1..=top].fill(0.0);
            for k in &reached {
                derivs[tops[k - 1] + 1..=tops[*k]].fill(0.0);
            }
            each.push(read(amount, &vector)?);
        }
        Ok(each)
    }

    // The fixed-width scheduler alone selects the FRA path. RiskPool sizes
    // later blocks from recorded bytes and must retain its original graph.
    fn scheduled_block(
        trades: &[super::Trade],
        keys: Option<&[u32]>,
        market: &MarketContext,
        reporting: Currency,
        tape: &mut Tape<f64>,
    ) -> Result<BlockRisk, RiskError> {
        if let Some(ids) = keys
            && ids.len() == trades.len()
            && Self::fra_block_eligible(trades, market, reporting)
        {
            return Self::risk_fra_block(trades, ids, market, tape);
        }
        Self::risk_block(trades, keys, market, reporting, tape)
    }

    fn fra_block_eligible(
        trades: &[super::Trade],
        market: &MarketContext,
        reporting: Currency,
    ) -> bool {
        let Some(date) = market.as_of() else {
            return false;
        };
        !trades.is_empty()
            && trades.iter().all(|t| {
                matches!(t.instrument.as_ref(), crate::AnyInstrument::Fra(_))
                    && t.instrument.currency() == reporting
                    && t.quantity_at(date) == 1.
            })
    }

    // Keep the separately rounded amounts for the cross-block fold. Only
    // the running total needs a slot for the reverse pass.
    fn risk_fra_block(
        trades: &[super::Trade],
        keys: &[u32],
        market: &MarketContext,
        tape: &mut Tape<f64>,
    ) -> Result<BlockRisk, RiskError> {
        use crate::market::pricers::fra_settlement;
        use crate::qad::tape::adjoint::accumulate_product;
        use crate::{PricingError, YieldCurve};

        let mut lifted = market.lift::<Adjoint<f64>>();
        let _recording = tape.record();
        lifted.register(tape);
        let view = market.view(&lifted)?;
        // Match value_trades_converting's initial validation before resolving keys.
        view.fx_view()?;
        let mut resolved = Vec::new();
        let mut slots = None;
        let mut amounts = Vec::with_capacity(trades.len());
        let mut total = Adjoint::<f64>::from(0.);
        for (trade, &key) in trades.iter().zip(keys) {
            let crate::AnyInstrument::Fra(fra) = trade.instrument.as_ref() else {
                unreachable!("checked before recording")
            };
            let index = Self::kept_key_view(trade, key as usize, &view, &mut resolved, &mut slots)?;
            let pricing = &resolved[index];
            if fra.accrual_start < pricing.as_of {
                amounts.push(0.);
                total += Adjoint::from(0.);
                continue;
            }
            let named = |e: PricingError| e.in_trade(&trade.id);
            let settlement = fra_settlement(fra, pricing).map_err(named)?;
            let df = pricing
                .disc
                .discount(fra.accrual_start)
                .map_err(PricingError::from)
                .map_err(named)?;
            amounts.push(accumulate_product(&mut total, settlement, df));
        }
        Adjoint::ensure_recorded_all(std::slice::from_mut(&mut total), tape);
        total.set_adjoint(tape, 1.);
        tape.sweep();
        Ok((amounts, view.dense_adjoints(tape)?))
    }

    /// One block's risk pass on `tape`: the pass [`risk_with`] makes of a
    /// whole book, over `trades` alone, handing back each trade's amount and
    /// the dense adjoints rather than their labelled vector.
    ///
    /// [`risk_with`]: crate::market::store::risk_with
    pub(super) fn risk_block(
        trades: &[super::Trade],
        keys: Option<&[u32]>,
        market: &MarketContext,
        reporting: Currency,
        tape: &mut Tape<f64>,
    ) -> Result<BlockRisk, RiskError> {
        let mut lifted = market.lift::<Adjoint<f64>>();
        let _recording = tape.record();
        lifted.register(tape);
        let view = market.view(&lifted)?;
        let mut amounts = Vec::with_capacity(trades.len());
        let mut total = Adjoint::<f64>::from(0.0);
        Self::value_trades(trades, keys, &view, reporting, |amount| {
            amounts.push(amount.value());
            total += amount;
        })?;
        Adjoint::ensure_recorded_all(std::slice::from_mut(&mut total), tape);
        total.set_adjoint(tape, 1.0);
        tape.sweep();
        Ok((amounts, view.dense_adjoints(tape)?))
    }
}

/// A registered handle's tape slot, as an index.
fn slot(x: &Adjoint<f64>) -> usize {
    usize::try_from(x.slot()).expect("a slot")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};
    use crate::statics::calendars::center;
    use crate::{
        AnyInstrument, CollateralSpec, Curve, DayCountFraction, Direction, Period, PeriodUnit,
        PiecewiseDiscount, Schedule, Trade, VanillaSwap,
    };
    use jiff::civil::Date;
    use std::sync::Arc;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    fn usd() -> Currency {
        "USD".parse().expect("a currency")
    }

    fn market() -> MarketContext {
        let curve = Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                d(2026, 1, 1),
                &[
                    (d(2027, 1, 1), 0.9700),
                    (d(2029, 1, 1), 0.9000),
                    (d(2031, 1, 1), 0.8400),
                    (d(2036, 1, 1), 0.7000),
                ],
            )
            .expect("well formed"),
        ));
        MarketContext::new(d(2026, 1, 1))
            .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve))
            .with_projection("USD-SOFR", curve)
    }

    fn book(n: usize) -> Book {
        let trades = (0..n)
            .map(|i| {
                let years = 2 + i32::try_from(i % 9).expect("below nine");
                let sched = Schedule::builder(
                    d(2026, 1, 1),
                    d(2026 + years, 1, 1),
                    Period::new(1, PeriodUnit::Year),
                    center("USNY").as_ref(),
                )
                .build()
                .expect("a schedule");
                let step = f64::from(u32::try_from(i % 97).expect("below 97"));
                let terms = |direction| LegTerms {
                    notional: 1_000_000.0 + 1_000.0 * step,
                    day_count: DayCountFraction::Act360,
                    currency: usd(),
                    direction,
                    payment: PaymentRule::none(),
                };
                let swap = VanillaSwap::new(
                    fixed_rate_leg(&sched, &terms(Direction::Receive), 0.02 + 0.0002 * step),
                    ibor_leg(&sched, &terms(Direction::Pay), "USD-SOFR", 1.0, 0.0),
                    usd(),
                    "USD-SOFR",
                    CollateralSpec::Currency(usd()),
                );
                Trade::new(format!("swap-{i}"), AnyInstrument::Vanilla(swap), 1.0)
            })
            .collect();
        Book::of(trades)
    }

    #[test]
    fn trade_quantity_groups_match_independent_sweeps_of_shared_instruments() {
        let market = market();
        let shared = Arc::clone(&book(1).trades()[0].instrument);
        let trades: Vec<_> = [1., 0.5, 1., -1., 1., 1.]
            .into_iter()
            .enumerate()
            .map(|(i, q)| Trade::new(i.to_string(), Arc::clone(&shared), q))
            .collect();
        let book = Book::of(trades);
        for width in [1, 2, 3] {
            let ends: Vec<_> = (1..=book.trades().len()).map(|i| i % width == 0).collect();
            let actual = book
                .risk_by_group(&market, usd(), Some(&ends), |value, risk| {
                    Ok((value.to_bits(), risk.entries().to_vec()))
                })
                .expect("grouped risk");
            assert_eq!(actual.len(), book.trades().len() / width);
            for ((bits, rows), group) in actual.iter().zip(book.trades().chunks(width)) {
                let (value, risk) = Book::of(group.to_vec())
                    .risk_with(&market, &mut Tape::empty())
                    .expect("fresh sweep");
                assert_eq!(*bits, value.to_bits());
                assert_eq!(rows.as_slice(), risk.entries());
            }
        }
    }

    /// Bit-identity, not closeness: the blocks are fixed by the book, so one
    /// worker, two, or as many as there are blocks compute the same sums in
    /// the same order.
    #[test]
    fn the_result_does_not_depend_on_the_worker_count() {
        let market = market();
        let book = book(4 * RISK_BLOCK + 37);
        let (value, risk) = book.risk_in_blocks(&market, Some(1)).expect("risks");
        for workers in [2, 3, 5, 64] {
            let (again, other) = book.risk_in_blocks(&market, Some(workers)).expect("risks");
            assert_eq!(value.to_bits(), again.to_bits(), "{workers} workers");
            assert_eq!(risk.entries(), other.entries(), "{workers} workers");
        }
        let (offered, machine) = book.risk_in_blocks(&market, None).expect("risks");
        assert_eq!(value.to_bits(), offered.to_bits());
        assert_eq!(risk.entries(), machine.entries());
    }

    /// A Bermudan on a lattice of its own, exercisable yearly to `years`.
    fn bermudan(id: usize, years: i32) -> Trade {
        let vanilla = book(9).trades()[8].instrument.as_ref().clone();
        let AnyInstrument::Vanilla(swap) = vanilla else {
            unreachable!("the book is swaps")
        };
        let option = crate::BermudanSwaption::new(
            crate::SwaptionUnderlying::Vanilla(swap),
            (1..=years).map(|y| d(2026 + y, 1, 1)).collect(),
            0.03,
            crate::Side::Payer,
        )
        .expect("a Bermudan");
        Trade::new(
            format!("berm-{id}"),
            AnyInstrument::BermudanSwaption(Box::new(option)),
            1.0,
        )
    }

    /// Lattice trades end a block long before 256 of them, swaps beside them
    /// or not, and the result is still the book's alone: the same bits on one
    /// thread and on many, the serial value, the single recording's risk.
    #[test]
    fn lattice_trades_fill_blocks_of_their_own() {
        let market = market().with_hull_white(usd(), 0.03, 0.01);
        let mut trades = book(3).trades().to_vec();
        trades.extend((0..6).map(|i| bermudan(i, 2 + i32::try_from(i % 3).expect("small") * 3)));
        trades.extend(book(2).trades().to_vec());
        let book = Book::of(trades);
        let blocks = book.risk_spans(&market);
        assert!(blocks.len() > 1, "{blocks:?}");
        assert_eq!(blocks.last().expect("a block").span.end, book.len());
        assert!(blocks.windows(2).all(|w| w[0].span.end == w[1].span.start));

        let (value, risk) = book.risk_in_blocks(&market, Some(1)).expect("risks");
        let (again, other) = book.risk_in_blocks(&market, Some(4)).expect("risks");
        assert_eq!(value.to_bits(), again.to_bits());
        assert_eq!(risk.entries(), other.entries());
        assert_eq!(
            value.to_bits(),
            book.npv_on(&market).expect("values").to_bits()
        );
        let (_, whole) = book.risk_with(&market, &mut Tape::empty()).expect("risks");
        assert_eq!(risk.entries().len(), whole.entries().len());
        for (a, b) in risk.entries().iter().zip(whole.entries()) {
            assert_eq!(a.id, b.id);
            assert!(
                (a.value - b.value).abs() <= 1e-9 * b.value.abs().max(1.0),
                "{a:?} against {b:?}"
            );
        }
    }

    /// A lattice block's tape is sized before it records. Growing there costs
    /// every worker the buffers it outgrows, which is what the sizing avoids.
    #[test]
    fn a_lattice_block_does_not_outgrow_its_tape() {
        let market = market().with_hull_white(usd(), 0.03, 0.01);
        let trades = [4, 6, 8].map(|years| bermudan(0, years)).to_vec();
        let book = Book::of(trades);
        for block in book.risk_spans(&market) {
            let mut tape = block.tape().expect("a lattice block");
            let sized = tape.memory_bytes();
            Book::risk_block(
                &book.trades()[block.span.clone()],
                None,
                &market,
                usd(),
                &mut tape,
            )
            .expect("risks");
            assert_eq!(tape.memory_bytes(), sized, "{block:?}");
        }
    }

    /// A threaded valuation is the serial fold to the bit, by trade and in
    /// total, in the passive mode and the second-order one.
    #[test]
    fn a_threaded_valuation_is_the_serial_one() {
        use crate::market::frame::Column;
        use crate::qad::SecondOrderForward;
        let market = market();
        let book = book(4_500);
        let alone: Vec<f64> = book
            .trades()
            .iter()
            .map(|t| t.instrument.npv(&market).expect("values") * t.quantity)
            .collect();
        let total = alone.iter().fold(0.0, |sum, v| sum + v);
        assert_eq!(
            book.npv_on(&market).expect("values").to_bits(),
            total.to_bits()
        );
        let rows = book.npv_by_trade_on(&market).expect("values");
        assert_eq!(rows["npv_pnl"], Column::Number(alone));

        let direction = vec![1e-4; market.lift::<f64>().parameters().len()];
        let lifted = market
            .lift_directional::<SecondOrderForward<f64>>(&direction)
            .expect("lifts");
        let view = market.view(&lifted).expect("views");
        let threaded = book.npv_with(&view).expect("values");
        let mut serial = SecondOrderForward::constant(0.0);
        Book::value_trades(book.trades(), None, &view, usd(), |v| serial += v).expect("values");
        assert_eq!(threaded.value().to_bits(), serial.value().to_bits());
        assert_eq!(
            threaded.second_derivative().to_bits(),
            serial.second_derivative().to_bits()
        );
    }

    /// A failure past the first span is the earliest trade's.
    #[test]
    fn a_threaded_valuation_names_the_earliest_failure() {
        let mut trades: Vec<_> = (0..4_500).map(fra_trade).collect();
        for i in [900, 901, 3_000] {
            let AnyInstrument::Fra(f) = Arc::make_mut(&mut trades[i].instrument) else {
                unreachable!()
            };
            f.index = "USD-NONE".into();
        }
        let error = Book::of(trades).npv_on(&market()).unwrap_err();
        assert!(format!("{error:?}").contains("F900"), "{error:?}");
    }

    /// The convenience entry splits a book exactly when it is past one block.
    #[test]
    fn a_book_of_one_block_is_not_split() {
        let market = market();
        let book = book(RISK_BLOCK);
        let mut tape = Tape::<f64>::empty();
        let (value, risk) = book.risk_with(&market, &mut tape).expect("risks");
        let (again, other) = book.risk_on(&market).expect("risks");
        assert_eq!(value.to_bits(), again.to_bits());
        assert_eq!(risk.entries(), other.entries());
    }
    fn fra_trade(id: usize) -> Trade {
        let fra = crate::ForwardRateAgreement {
            index: "USD-SOFR".into(),
            currency: usd(),
            collateral: CollateralSpec::Currency(usd()),
            accrual_start: d(2026, 4, 1),
            accrual_end: d(2026, 7, 1),
            fixing_date: d(2026, 3, 30),
            day_count: DayCountFraction::Act360,
            notional: 1e6,
            struck_rate: 0.03,
            side: crate::Side::Payer,
        };
        Trade::new(format!("F{id}"), AnyInstrument::Fra(fra), 1.)
    }

    #[test]
    fn fra_dispatch_requires_an_entire_eligible_slice() {
        let m = market();
        let mut trades = vec![fra_trade(0); RISK_BLOCK];
        let valid = |slice: &[Trade]| Book::fra_block_eligible(slice, &m, usd());
        let mut tape = Tape::<f64>::empty();
        let _guard = tape.record();
        let position = tape.position();
        assert!(valid(&trades));
        assert!(!valid(&[]));
        assert!(!Book::fra_block_eligible(
            &trades,
            &MarketContext::undated(),
            usd()
        ));
        assert!(!Book::fra_block_eligible(
            &trades,
            &m,
            "EUR".parse().unwrap()
        ));
        assert!(
            trades[0]
                .unwind(d(2026, 1, 1), d(2026, 1, 1), None, 0., 0.)
                .is_err()
        );
        for q in [1. + f64::EPSILON, -1., 0., 0.5] {
            trades[RISK_BLOCK - 1].quantity = q;
            assert!(!valid(&trades));
        }
        trades[RISK_BLOCK - 1] = book(1).trades()[0].clone();
        assert!(!valid(&trades));
        assert_eq!(tape.position(), position);
    }

    #[test]
    fn fra_dispatch_matches_ordinary_risk_in_booking_order() {
        let m = market();
        let mut trades: Vec<_> = (0..RISK_BLOCK).map(fra_trade).collect();
        let mut tape = Tape::empty();
        let mut check = |ts: &[Trade], keys: Option<&[u32]>, saved| {
            let ordinary = Book::risk_block(ts, keys, &m, usd(), &mut tape).unwrap();
            let count = tape.statement_count();
            let actual = Book::scheduled_block(ts, keys, &m, usd(), &mut tape).unwrap();
            assert_eq!(count, tape.statement_count() + saved);
            for (a, b) in [(ordinary.0, actual.0), (ordinary.1, actual.1)] {
                assert!(
                    a.iter()
                        .map(|v| v.to_bits())
                        .eq(b.iter().map(|v| v.to_bits()))
                );
            }
        };
        let ids = [3; RISK_BLOCK];
        check(&trades, None, 0);
        for n in [1, 2, 255, 256] {
            check(&trades[..n], Some(&ids[..n]), n - 1);
        }
        trades[255].quantity = -1.;
        check(&trades, Some(&ids), 0);
        trades[255].quantity = 1.;
        let crate::AnyInstrument::Fra(f) = Arc::make_mut(&mut trades[1].instrument) else {
            unreachable!()
        };
        f.accrual_start = d(2025, 12, 31);
        check(&trades, Some(&ids), 254);
    }

    #[test]
    fn fra_dispatch_reports_first_missing_fixing_across_blocks() {
        let mut trades: Vec<_> = (0..513).map(fra_trade).collect();
        for i in [255, 256, 512] {
            let AnyInstrument::Fra(f) = Arc::make_mut(&mut trades[i].instrument) else {
                unreachable!()
            };
            f.fixing_date = d(2025, 12, 30);
        }
        let m = market();
        let b = Book::of(trades);
        let expected = Book::risk_block(
            &b.trades()[..256],
            Some(&[0; 256]),
            &m,
            usd(),
            &mut Tape::empty(),
        )
        .unwrap_err();
        let message = format!("{expected:?}");
        assert!(message.contains("F255"));
        for w in [1, 4] {
            let actual = b.risk_in_blocks(&m, Some(w)).unwrap_err();
            assert_eq!(format!("{actual:?}"), message);
        }
    }
}
