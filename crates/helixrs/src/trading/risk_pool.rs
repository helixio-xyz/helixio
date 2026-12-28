//! Persistent workers for repeated aggregate risk requests.
use super::{
    Book, Currency, KeyGroups, MarketContext, RiskError, RiskVector, Tape, risk_blocks::RISK_BLOCK,
    workload::block_from,
};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

// Keep the adaptation schedule independent of the machine and thread count.
const WAVE: usize = 16;

struct Job {
    book: Arc<Book>,
    market: Arc<MarketContext>,
    reporting: Currency,
    range: std::ops::Range<usize>,
    target: usize,
    reply: mpsc::Sender<Block>,
}
struct Block {
    start: usize,
    bytes: usize,
    result: Result<(Vec<f64>, Vec<f64>), RiskError>,
}

fn work(inbox: mpsc::Receiver<Job>) {
    let mut tape = Tape::empty();
    for job in inbox {
        let book = &job.book;
        let keys = book
            .key_groups
            .get_or_init(|| KeyGroups::of(&book.trades))
            .as_ref()
            .map(|g| &g.of[job.range.clone()]);
        let result = Book::risk_block(
            &book.trades[job.range.clone()],
            keys,
            &job.market,
            job.reporting,
            &mut tape,
        );
        let bytes = tape.recorded_bytes();
        if tape.memory_bytes() > job.target.saturating_mul(2) {
            tape = Tape::empty();
        }
        let _ = job.reply.send(Block {
            start: job.range.start,
            bytes,
            result,
        });
    }
}

/// Reusable worker threads, each owning an independent reverse-mode tape.
///
/// Keep the pool across calls. The tape target is a per-worker sizing hint,
/// not a process memory limit. Each request starts at 32 trades per block
/// and uses live tape bytes to size subsequent blocks between 1 and 256. A
/// block ends sooner where trades on a lattice or a tree fill it.
/// A single expensive trade or a change in product mix can exceed the target.
/// Dropping the pool closes the queues and joins the workers.
pub struct RiskPool {
    queues: Vec<mpsc::Sender<Job>>,
    threads: Vec<JoinHandle<()>>,
    target: usize,
}

impl Drop for RiskPool {
    fn drop(&mut self) {
        self.queues.clear();
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

impl RiskPool {
    /// Start up to sixteen workers. A wave contains at most sixteen blocks.
    ///
    /// # Errors
    /// Rejects zero workers, more than sixteen workers, zero target bytes
    /// or failure to start a thread.
    pub fn new(workers: usize, tape_bytes: usize) -> std::io::Result<Self> {
        if !(1..=WAVE).contains(&workers) || tape_bytes == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "expected 1..=16 workers and a positive tape target",
            ));
        }
        let mut pool = Self {
            queues: Vec::new(),
            threads: Vec::new(),
            target: tape_bytes,
        };
        for i in 0..workers {
            let (tx, rx) = mpsc::channel();
            pool.threads.push(
                thread::Builder::new()
                    .name(format!("book-risk-{i}"))
                    .spawn(move || work(rx))?,
            );
            pool.queues.push(tx);
        }
        Ok(pool)
    }

    /// Price and differentiate a book on one immutable market snapshot.
    /// Values accumulate in booking order. Adjoints accumulate in block
    /// order, so changing the byte target can change their last bits.
    ///
    /// # Errors
    /// Returns the earliest failing trade in booking order or a market error.
    ///
    /// # Panics
    /// Panics if a worker panicked while processing a request.
    pub fn risk_on(
        &mut self,
        book: &Arc<Book>,
        market: &Arc<MarketContext>,
    ) -> Result<(f64, RiskVector), RiskError> {
        if book.trades.is_empty() {
            return book.risk_on(market);
        }
        let Some(reporting) = book.reporting_currency()? else {
            return Ok((0., RiskVector::new(Vec::new())));
        };
        let mut value = 0.;
        let mut adjoints = Vec::<f64>::new();
        let mut start = 0;
        let mut width = 32;
        while start < book.trades.len() {
            let (reply, results) = mpsc::channel();
            let mut sent = 0;
            while sent < WAVE && start < book.trades.len() {
                let end = block_from(&book.trades, start, width, market.as_of())
                    .span
                    .end;
                self.queues[sent % self.queues.len()]
                    .send(Job {
                        book: Arc::clone(book),
                        market: Arc::clone(market),
                        reporting,
                        range: start..end,
                        target: self.target,
                        reply: reply.clone(),
                    })
                    .expect("risk worker stopped");
                sent += 1;
                start = end;
            }
            drop(reply);
            let mut done: Vec<_> = results.into_iter().collect();
            assert_eq!(done.len(), sent, "risk worker stopped");
            done.sort_unstable_by_key(|b| b.start);
            let mut per_trade = 1;
            for block in done {
                let (amounts, gradient) = block.result?;
                per_trade = per_trade.max(block.bytes.div_ceil(amounts.len()));
                for pv in amounts {
                    value += pv;
                }
                if adjoints.is_empty() {
                    adjoints = gradient;
                } else {
                    for (total, x) in adjoints.iter_mut().zip(gradient) {
                        *total += x;
                    }
                }
            }
            width = (self.target / per_trade).clamp(1, RISK_BLOCK);
        }
        Ok((value, market.risk_vector(|i| adjoints[i])))
    }
}
