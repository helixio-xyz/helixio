//! How much work a trade is, how a book is cut into blocks of it, and the
//! threads that run the blocks.
//!
//! Most trades cost about what a swap costs. A trade on a short-rate lattice,
//! a binomial tree or a finite pool costs hundreds to thousands of times
//! that, in time and in what a reverse-mode recording of it holds, so a count
//! of trades says nothing about a book of them. [`nodes`] estimates the size
//! of that model from the contract and the valuation date.
//!
//! The blocks are a function of the trades and the date alone. Threads decide
//! where a block runs, never what it holds.

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};

use jiff::civil::Date;

use super::Trade;
use crate::qad::Tape;

/// The most model nodes one block records on a tape, past its first trade:
/// roughly 90 MiB of recording at the 1.4 kB a lattice node takes.
const BLOCK_NODES: usize = 1 << 16;

/// The most model nodes being recorded at once over all threads, unless one
/// block alone holds more: roughly 1 GiB of recording.
const LIVE_NODES: usize = 13 << 16;

/// What a lattice node records, a little over what a Bermudan and a callable
/// bond measure. A page of the capacity never written costs nothing.
const STATEMENTS_PER_NODE: usize = 38;
const OPERATIONS_PER_NODE: usize = 64;

/// How many model nodes take about as long to value as one swap.
const NODES_PER_TRADE: usize = 200;

/// The nodes of the model `trade` is valued on from `as_of`, as the product
/// estimates them.
fn nodes(trade: &Trade, as_of: Option<Date>) -> usize {
    as_of.map_or(0, |as_of| trade.instrument.model_nodes(as_of))
}

/// A run of consecutive trades and the model nodes they hold.
#[derive(Clone, Debug)]
pub(super) struct Block {
    pub(super) span: Range<usize>,
    nodes: usize,
}

impl Block {
    /// A tape sized to record the block without growing, or `None` for a
    /// block without a model trade. Growing to hundreds of megabytes by
    /// doubling leaves as much again in discarded buffers, on every worker.
    pub(super) fn tape(&self) -> Option<Tape<f64>> {
        (self.nodes > 0).then(|| {
            Tape::with_capacity(
                self.nodes * STATEMENTS_PER_NODE,
                self.nodes * OPERATIONS_PER_NODE,
            )
        })
    }
}

/// The block of `trades` starting at `start`: up to `limit` trades, ending
/// early before the trade that takes it past [`BLOCK_NODES`].
pub(super) fn block_from(
    trades: &[Trade],
    start: usize,
    limit: usize,
    as_of: Option<Date>,
) -> Block {
    let mut held = 0;
    let mut end = start;
    for trade in &trades[start..trades.len().min(start + limit)] {
        let more = nodes(trade, as_of);
        if end > start && held + more > BLOCK_NODES {
            break;
        }
        held += more;
        end += 1;
    }
    Block {
        span: start..end,
        nodes: held,
    }
}

/// `trades` cut into consecutive blocks for recording, each as
/// [`block_from`] ends it. Without a model trade every block but the last
/// holds exactly `limit`.
pub(super) fn recording_blocks(trades: &[Trade], limit: usize, as_of: Option<Date>) -> Vec<Block> {
    let mut blocks = Vec::with_capacity(trades.len().div_ceil(limit));
    let mut start = 0;
    while start < trades.len() {
        let block = block_from(trades, start, limit, as_of);
        start = block.span.end;
        blocks.push(block);
    }
    blocks
}

/// What `trade` costs to value, in swaps.
pub(super) fn cost(trade: &Trade, as_of: Option<Date>) -> usize {
    1 + nodes(trade, as_of) / NODES_PER_TRADE
}

/// `trades` cut into consecutive spans of about `target` of [`cost`] each.
pub(super) fn valuation_spans(
    trades: &[Trade],
    target: usize,
    as_of: Option<Date>,
) -> Vec<Range<usize>> {
    let (mut spans, mut start, mut held) = (Vec::new(), 0, 0);
    for (i, trade) in trades.iter().enumerate() {
        held += cost(trade, as_of);
        if held >= target {
            spans.push(start..i + 1);
            (start, held) = (i + 1, 0);
        }
    }
    if start < trades.len() {
        spans.push(start..trades.len());
    }
    spans
}

/// Runs `run` for each of `count` items on `workers` threads, the calling one
/// included and working on `own`, each other on a state `fresh` makes. The
/// results come back in item order.
///
/// Items are claimed in order. One past the earliest failure seen so far is
/// skipped, as its result could not be used, and every item before that
/// failure still runs, so the error is the earliest item's.
pub(super) fn in_order<S, T: Send, E: Send>(
    count: usize,
    workers: usize,
    own: &mut S,
    fresh: impl Fn() -> S + Sync,
    run: impl Fn(&mut S, usize) -> Result<T, E> + Sync,
) -> Result<Vec<T>, E> {
    let next = AtomicUsize::new(0);
    let failed = AtomicUsize::new(usize::MAX);
    let work = |state: &mut S| {
        let mut done = Vec::new();
        loop {
            let item = next.fetch_add(1, Ordering::Relaxed);
            if item >= count || item > failed.load(Ordering::Relaxed) {
                return done;
            }
            let result = run(state, item);
            if result.is_err() {
                failed.fetch_min(item, Ordering::Relaxed);
            }
            done.push((item, result));
        }
    };
    let mut results: Vec<Option<Result<T, E>>> = (0..count).map(|_| None).collect();
    let mut place = |done: Vec<(usize, Result<T, E>)>| {
        for (item, result) in done {
            results[item] = Some(result);
        }
    };
    if workers <= 1 {
        place(work(own));
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (1..workers)
                .map(|_| scope.spawn(|| work(&mut fresh())))
                .collect();
            place(work(own));
            for handle in handles {
                place(
                    handle
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                );
            }
        });
    }
    results
        .into_iter()
        .map(|result| {
            // Every item before the earliest failure ran, so the first item
            // without a result lies past a failure already returned.
            result
                .unwrap_or_else(|| unreachable!("an item before the earliest failure was skipped"))
        })
        .collect()
}

/// The model nodes being recorded at once, held to [`LIVE_NODES`].
#[derive(Default)]
pub(super) struct Recording {
    live: Mutex<usize>,
    freed: Condvar,
}

/// A block's share of a [`Recording`], given back when dropped.
pub(super) struct Admitted<'a> {
    to: &'a Recording,
    nodes: usize,
}

impl Recording {
    /// Waits until `block` fits beside what is being recorded, or nothing is.
    pub(super) fn admit(&self, block: &Block) -> Admitted<'_> {
        if block.nodes > 0 {
            let live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
            let mut live = self
                .freed
                .wait_while(live, |live| *live > 0 && *live + block.nodes > LIVE_NODES)
                .unwrap_or_else(PoisonError::into_inner);
            *live += block.nodes;
        }
        Admitted {
            to: self,
            nodes: block.nodes,
        }
    }
}

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        if self.nodes > 0 {
            *self.to.live.lock().unwrap_or_else(PoisonError::into_inner) -= self.nodes;
            self.to.freed.notify_all();
        }
    }
}
