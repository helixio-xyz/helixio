//! Independent scenarios over one immutable book and base market.
use super::{
    AnyInstrument, Book, CurrencyPair, CurveId, MarketContext, PricingError, PricingRiskFactors,
    RiskError, RiskVector, Trade,
};
use crate::market::risk::RiskEntry;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) enum Dependency {
    Curve(CurveId),
    Fx,
    Vol(CurrencyPair),
    Any,
}

// None means a full revaluation. A weak handle prevents a stale plan
// from matching a replacement snapshot at a recycled address.
type Plan = Option<Arc<[usize]>>;
struct JobPlan {
    market: Weak<MarketContext>,
    selection: Plan,
    elapsed_ns: AtomicU64,
}
type Plans = VecDeque<Arc<JobPlan>>;
struct Retained {
    affected: Arc<[usize]>,
    pv: f64,
    risk: RiskVector,
}

const HISTORY: usize = 16;

/// An immutable base valuation with an index from market inputs to trades.
/// Every update is relative to the original snapshot. Rebuild after changing
/// the book, external calendar definitions or the desired base market.
pub struct BookCache {
    book: Arc<Book>,
    base: Arc<MarketContext>,
    index: HashMap<Dependency, Vec<usize>>,
    amounts: Vec<f64>,
    reporting: Option<super::Currency>,
    prefix: Vec<f64>,
    ends: Vec<bool>,
    risks: OnceLock<Vec<RiskVector>>,
    retained: Mutex<VecDeque<Arc<Retained>>>,
    plans: Mutex<Plans>,
}

impl BookCache {
    /// Price the base in booking order. Risk is populated on first use.
    ///
    /// # Errors
    /// Returns the base book's valuation or declaration error.
    pub fn new(book: Arc<Book>, base: Arc<MarketContext>) -> Result<Self, PricingError> {
        let reporting = book.reporting_currency()?;
        let mut index: HashMap<Dependency, Vec<usize>> = HashMap::new();
        let mut amounts = Vec::with_capacity(book.trades.len());
        let mut ends = vec![true; book.trades.len()];
        let mut previous = Vec::new();
        let lifted = base.lift::<f64>();
        let view = base.view(&lifted)?;
        if let Some(ccy) = reporting {
            let keys = book
                .key_groups
                .get_or_init(|| super::KeyGroups::of(&book.trades))
                .as_ref();
            Book::value_trades(
                &book.trades,
                keys.map(|k| k.of.as_slice()),
                &view,
                ccy,
                |x| amounts.push(x),
            )?;
            // A block of the risk pass ends a group whatever the next holds.
            let mut starts_block = vec![false; book.trades.len()];
            for block in book.risk_spans(&base) {
                starts_block[block.span.start] = true;
            }
            for (i, t) in book.trades.iter().enumerate() {
                let f = t.risk_factors()?;
                let curves = f.curves();
                // Conversion can read collateral-dependent settlement factors.
                // A composite curve can read keys outside the declaration.
                if t.instrument.currency() != ccy
                    || !matches!(
                        t.instrument.as_ref(),
                        AnyInstrument::Vanilla(_)
                            | AnyInstrument::Ois(_)
                            | AnyInstrument::Callable(_)
                            | AnyInstrument::Cds(_)
                            | AnyInstrument::FxForward(_)
                            | AnyInstrument::FxOption(_)
                    )
                    || curves
                        .iter()
                        .any(|(_, id)| base.discount_ratio_sources(id).is_some())
                {
                    previous.clear();
                    index.entry(Dependency::Any).or_default().push(i);
                    continue;
                }
                let mut deps = Vec::with_capacity(curves.len() + 2);
                deps.extend(curves.into_iter().map(|(_, id)| Dependency::Curve(id)));
                if f.axes().contains(super::RiskAxis::Fx) {
                    deps.push(Dependency::Fx);
                }
                if let Some(pair) = f.fx_vol {
                    deps.push(Dependency::Vol(pair));
                }
                if !starts_block[i] && deps == previous {
                    ends[i - 1] = false;
                }
                for key in &deps {
                    if let Some(rows) = index.get_mut(key) {
                        rows.push(i);
                    } else {
                        index.insert(key.clone(), vec![i]);
                    }
                }
                previous = deps;
            }
        }
        let mut prefix = Vec::with_capacity(amounts.len() + 1);
        prefix.push(0.);
        for (i, x) in amounts.iter().enumerate() {
            prefix.push(prefix[i] + x);
        }
        Ok(Self {
            book,
            base,
            index,
            amounts,
            reporting,
            prefix,
            ends,
            risks: OnceLock::new(),
            retained: Mutex::default(),
            plans: Mutex::default(),
        })
    }

    fn affected(&self, market: &MarketContext) -> Plan {
        let mut changes = self.base.changed_inputs(market)?;
        if !changes.is_empty() {
            changes.push(Dependency::Any);
        }
        let mut ids = Vec::new();
        for key in changes {
            if let Some(rows) = self.index.get(&key) {
                ids.extend_from_slice(rows);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        (ids.len() != self.amounts.len()).then(|| ids.into())
    }

    fn plan(&self, market: &Arc<MarketContext>) -> Arc<JobPlan> {
        let handle = Arc::downgrade(market);
        let mut plans = self
            .plans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(plan) = plans.iter().find(|p| p.market.ptr_eq(&handle)) {
            return plan.clone();
        }
        drop(plans);
        let plan = Arc::new(JobPlan {
            market: handle,
            selection: self.affected(market),
            elapsed_ns: AtomicU64::new(0),
        });
        plans = self
            .plans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if plans.len() == HISTORY {
            plans.pop_front();
        }
        plans.push_back(plan.clone());
        plan
    }

    fn select(&self, ids: &[usize]) -> Vec<Trade> {
        ids.iter().map(|&i| self.book.trades[i].clone()).collect()
    }

    /// Return reporting-currency PV and number of trades repriced.
    ///
    /// # Errors
    /// Propagates pricing errors from the scenario market.
    pub fn npv_on(&self, market: &MarketContext) -> Result<(f64, usize), PricingError> {
        self.price(market, self.affected(market).as_deref())
    }

    fn price(
        &self,
        market: &MarketContext,
        plan: Option<&[usize]>,
    ) -> Result<(f64, usize), PricingError> {
        let Some(ids) = plan else {
            return Ok((self.book.npv_on(market)?, self.amounts.len()));
        };
        let Some(&first) = ids.first() else {
            return Ok((self.prefix[self.amounts.len()], 0));
        };
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        // Replay only the suffix, preserving the serial addition order even
        // when changed and unchanged positions almost cancel.
        let mut pv = self.prefix[first];
        let mut start = first;
        if let Some(ccy) = self.reporting {
            if ids.len() > 1 && ids.windows(2).all(|pair| pair[1] > pair[0] + 1) {
                // Isolated trades can share resolution and integration work
                // in one pass. Gather only these trades, never the full book.
                let mut at = 0;
                Book::value_trades(&self.select(ids), None, &view, ccy, |x| {
                    for amount in &self.amounts[start..ids[at]] {
                        pv += amount;
                    }
                    pv += x;
                    start = ids[at] + 1;
                    at += 1;
                })?;
            } else {
                // Borrow contiguous runs. One lift serves every run, including
                // separate positions with the same identifier.
                for run in ids.chunk_by(|a, b| *b == *a + 1) {
                    let from = run[0];
                    for amount in &self.amounts[start..from] {
                        pv += amount;
                    }
                    start = from + run.len();
                    let keys = self
                        .book
                        .key_groups
                        .get()
                        .and_then(Option::as_ref)
                        .filter(|_| run.len() > 1)
                        .map(|k| &k.of[from..start]);
                    Book::value_trades(&self.book.trades[from..start], keys, &view, ccy, |x| {
                        pv += x;
                    })?;
                }
            }
        }
        for amount in &self.amounts[start..] {
            pv += amount;
        }
        Ok((pv, ids.len()))
    }

    fn unchanged(
        &self,
        ids: &Arc<[usize]>,
        ccy: super::Currency,
    ) -> Result<Arc<Retained>, RiskError> {
        let lock = || {
            self.retained
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        if let Some(hit) = lock().iter().find(|r| r.affected == *ids) {
            return Ok(hit.clone());
        }
        if self.risks.get().is_none() {
            let base = self
                .book
                .risk_by_group(&self.base, ccy, Some(&self.ends), |_, r| Ok(r.clone()))?;
            let _ = self.risks.set(base);
        }
        let base = self.risks.get().expect("base risk initialized");
        let mut sums = BTreeMap::new();
        let mut pv = 0.;
        let mut changed = ids.iter().copied().peekable();
        let mut groups = base.iter();
        // Neighbours share a seed only when they have identical dependency
        // sets. A group's final position therefore decides for the whole group.
        for (i, end) in self.ends.iter().enumerate() {
            let keep = changed.next_if_eq(&i).is_none();
            if keep {
                pv += self.amounts[i];
            }
            if *end {
                let r = groups.next().expect("one vector per group");
                if keep {
                    for e in r.entries() {
                        *sums.entry(e.id.clone()).or_insert(0.) += e.value;
                    }
                }
            }
        }
        let risk = RiskVector::new(
            sums.into_iter()
                .filter(|(_, v)| *v != 0.)
                .map(|(id, value)| RiskEntry { id, value })
                .collect(),
        );
        let item = Arc::new(Retained {
            affected: ids.clone(),
            pv,
            risk,
        });
        let mut history = lock();
        if history.len() == HISTORY {
            history.pop_front();
        }
        history.push_back(item.clone());
        Ok(item)
    }

    /// Recompute affected derivatives and retain unaffected group totals.
    /// The first partial call also records the base trades. The order of
    /// derivative additions can differ from a whole-book reverse sweep.
    ///
    /// # Errors
    /// Returns valuation or derivative read-back errors.
    /// # Panics
    /// Like a book risk pass, cannot run inside another recording.
    pub fn risk_on(&self, market: &MarketContext) -> Result<(f64, RiskVector, usize), RiskError> {
        let Some(ids) = self.affected(market) else {
            let (pv, risk) = self.book.risk_on(market)?;
            return Ok((pv, risk, self.amounts.len()));
        };
        let Some(ccy) = self.reporting else {
            return Ok((0., RiskVector::default(), 0));
        };
        let kept = self.unchanged(&ids, ccy)?;
        if ids.is_empty() {
            return Ok((kept.pv, kept.risk.clone(), 0));
        }
        let (value, risk) = Book::of(self.select(&ids))
            .reporting_in(ccy)
            .risk_on(market)?;
        let mut entries = kept.risk.entries().to_vec();
        let original = entries.len();
        for entry in risk.entries() {
            match entries[..original].binary_search_by(|other| other.id.cmp(&entry.id)) {
                Ok(at) => entries[at].value += entry.value,
                Err(_) => entries.push(entry.clone()),
            }
        }
        entries.retain(|e| e.value != 0.);
        Ok((kept.pv + value, RiskVector::new(entries), ids.len()))
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// Persistent workers for independent scenarios over a shared cache.
pub struct ScenarioPool {
    queue: Option<mpsc::Sender<Job>>,
    workers: Vec<JoinHandle<()>>,
}

impl ScenarioPool {
    /// Start a fixed number of workers.
    /// # Errors
    /// Rejects zero workers and propagates thread creation failures.
    pub fn new(workers: usize) -> std::io::Result<Self> {
        if workers == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "zero workers",
            ));
        }
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let mut pool = Self {
            queue: Some(tx),
            workers: Vec::new(),
        };
        for _ in 0..workers {
            let rx = rx.clone();
            pool.workers
                .push(std::thread::Builder::new().spawn(move || {
                    loop {
                        let job = rx
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .recv();
                        let Ok(job) = job else { break };
                        job();
                    }
                })?);
        }
        Ok(pool)
    }

    /// Price in parallel and return PV and repriced count in input order.
    /// # Errors
    /// Returns the earliest scenario error in input order.
    /// # Panics
    /// Resumes a pricing panic on the calling thread.
    pub fn prices(
        &self,
        cache: &Arc<BookCache>,
        markets: &[Arc<MarketContext>],
    ) -> Result<Vec<(f64, usize)>, PricingError> {
        // Keep tiny requests on the caller. Dispatch the most work first
        // while collecting values and errors in the caller's order.
        if markets.len() <= 1 || self.workers.len() == 1 {
            return markets
                .iter()
                .map(|m| cache.price(m, cache.plan(m).selection.as_deref()))
                .collect();
        }
        let mut jobs: Vec<_> = markets
            .iter()
            .enumerate()
            .map(|(i, m)| (i, m, cache.plan(m)))
            .collect();
        // Snapshot the costs before sorting. Concurrent batches may
        // update the estimates while this request is being dispatched.
        let measured = jobs
            .iter()
            .all(|(_, _, p)| p.elapsed_ns.load(Ordering::Relaxed) > 0);
        if measured {
            jobs.sort_by_cached_key(|(_, _, p)| {
                std::cmp::Reverse(p.elapsed_ns.load(Ordering::Relaxed))
            });
        } else {
            jobs.sort_by_key(|(_, _, p)| {
                std::cmp::Reverse(
                    p.selection
                        .as_ref()
                        .map_or(cache.amounts.len(), |ids| ids.len()),
                )
            });
        }
        let mut replies = Vec::with_capacity(markets.len());
        for (i, market, plan) in jobs {
            let cache = cache.clone();
            let market = market.clone();
            let (tx, rx) = mpsc::channel();
            replies.push((i, rx));
            self.queue
                .as_ref()
                .expect("live pool")
                .send(Box::new(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let start = Instant::now();
                        let value = cache.price(&market, plan.selection.as_deref());
                        let nanos = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
                        plan.elapsed_ns.store(nanos.max(1), Ordering::Relaxed);
                        value
                    }));
                    let _ = tx.send(result);
                }))
                .expect("live worker");
        }
        replies.sort_unstable_by_key(|(i, _)| *i);
        replies
            .into_iter()
            .map(|(_, rx)| {
                rx.recv()
                    .expect("worker reply")
                    .unwrap_or_else(|p| std::panic::resume_unwind(p))
            })
            .collect()
    }
}

impl Drop for ScenarioPool {
    fn drop(&mut self) {
        self.queue.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}
