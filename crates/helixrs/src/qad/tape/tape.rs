// The tape owns its storage through a raw pointer and sweeps it unchecked.
#![allow(unsafe_code)]

#[path = "positions.rs"]
mod positions;
use crate::qad::real::Primitive;
pub use positions::{Position, PositionError};
use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr;

// Allocation happens per recording or rewind, never per operation.
fn fresh_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .expect("tape identity exhausted")
}

thread_local! {
    static ACTIVATION:Cell<u64>=const {Cell::new(0)};
    static ACTIVE_TAPE_F64: Cell<*mut ()> = const { Cell::new(ptr::null_mut()) };
}

mod sealed {
    /// Where a float type keeps its thread's active tape. Private, so the
    /// pointer cannot be read or replaced from outside this module and
    /// [`Taped`](super::Taped) cannot be implemented for a type that has no
    /// such slot.
    pub trait ActiveSlot {
        fn active() -> *mut ();
        fn set_active(ptr: *mut ());
    }
}

/// A float a tape can record: one with a per-thread slot for the active tape.
pub trait Taped: Primitive + sealed::ActiveSlot {}

impl sealed::ActiveSlot for f64 {
    #[inline]
    fn active() -> *mut () {
        ACTIVE_TAPE_F64.with(Cell::get)
    }
    #[inline]
    fn set_active(ptr: *mut ()) {
        ACTIVE_TAPE_F64.with(|c| c.set(ptr));
    }
}

impl Taped for f64 {}

#[derive(Debug, Clone, Copy)]
struct Operation<T: Taped> {
    multiplier: T,
    slot: u32,
}

/// A tape's storage: the recorded statements, their operands and the adjoints a sweep fills.
pub struct TapeData<T: Taped> {
    statements: Vec<u32>,
    operations: Vec<Operation<T>>,
    // Parallel edge derivatives only allocated for forward-over-reverse.
    edge_tangents: Vec<f64>,
    nested: bool,
    derivatives: Vec<T>,
    // Which recording this is; see `Adjoint`'s `epoch`.
    epoch: u64,
    // Materialized only when a suffix can be replaced.
    branch: u64,
    generations: Vec<u64>,
    bounded: bool,
    shortfall: Option<usize>,
}

/// The reverse-mode record of a calculation; it stays on the thread that created it.
pub struct Tape<T: Taped> {
    // Owned, and freed in `Drop`. Held as the raw pointer `Box::into_raw` gave
    // rather than as a `Box`: while the tape is active the recording functions
    // write through a copy of this pointer kept in a thread-local, and every
    // reference handed out here is a short reborrow of the same pointer. A
    // `Box` field would make each `&mut Tape` access assert unique ownership of
    // the data and invalidate that copy.
    data: ptr::NonNull<TapeData<T>>,
    // Activating a tape stores a pointer to `data` in a thread-local of the
    // activating thread, and dropping the tape clears the slot of the thread
    // it is dropped on. Sent to another thread while active, the tape would be
    // freed there and leave the first thread's slot dangling, so a tape stays
    // on the thread that made it.
    _not_send: PhantomData<*mut ()>,
}

impl<T: Taped> std::ops::Deref for Tape<T> {
    type Target = TapeData<T>;
    #[inline]
    fn deref(&self) -> &TapeData<T> {
        // SAFETY: `data` came from `Box::into_raw` and is freed only in `Drop`,
        // so it is valid for as long as `self` is borrowed.
        unsafe { self.data.as_ref() }
    }
}

impl<T: Taped> std::ops::DerefMut for Tape<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut TapeData<T> {
        // SAFETY: as in `deref`; `&mut self` and the tape being `!Send` leave
        // the recording functions on this thread as the only other writers,
        // and none of them runs while this reborrow is in use.
        unsafe { self.data.as_mut() }
    }
}

impl<T: Taped> Default for Tape<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T: Taped> Tape<T> {
    pub(crate) const UNIT: u32 = 1 << 31;

    pub(crate) const NEG: u32 = 1 << 30;

    pub(crate) const SLOT_MASK: u32 = (1 << 30) - 1;

    /// The most variables one recording can hold.
    pub const MAX_VARIABLES: u32 = 1 << 30;

    /// The statement capacity [`Tape::empty`] reserves.
    pub const DEFAULT_STATEMENTS: usize = 256;

    /// The operand capacity [`Tape::empty`] reserves.
    pub const DEFAULT_OPERATIONS: usize = 512;

    /// An empty tape with the default capacity.
    pub fn empty() -> Self {
        Self::with_capacity(Self::DEFAULT_STATEMENTS, Self::DEFAULT_OPERATIONS)
    }

    /// An empty tape with room for `n_statements` statements and `n_operations` operands before it grows.
    #[must_use]
    pub fn with_capacity(n_statements: usize, n_operations: usize) -> Self {
        let mut statements = Vec::with_capacity(n_statements + 1);
        statements.push(0);
        let data = Box::new(TapeData {
            statements,
            operations: Vec::with_capacity(n_operations),
            edge_tangents: Vec::new(),
            nested: false,
            derivatives: Vec::with_capacity(n_statements),
            epoch: fresh_id(),
            branch: 0,
            generations: Vec::new(),
            bounded: false,
            shortfall: None,
        });
        Tape {
            data: Box::into_non_null(data),
            _not_send: PhantomData,
        }
    }

    #[inline]
    fn data_ptr(&self) -> *mut TapeData<T> {
        self.data.as_ptr()
    }

    pub(crate) fn activate(&mut self) {
        if Self::get_active().is_some() {
            panic!("A tape is already active on this thread");
        }
        T::set_active(self.data_ptr().cast());
    }

    pub(crate) fn deactivate(&mut self) {
        if Self::get_active() == Some(self.data_ptr()) {
            T::set_active(ptr::null_mut());
        }
    }

    /// The tape recording on this thread, if one is.
    #[inline]
    pub(crate) fn get_active() -> Option<*mut TapeData<T>> {
        let ptr = T::active().cast::<TapeData<T>>();
        if ptr.is_null() { None } else { Some(ptr) }
    }

    /// Makes this the thread's active tape, keeping what it has recorded, until the returned guard is dropped.
    pub fn resume(&mut self) -> Recording<T> {
        let activation = fresh_id();
        self.activate();
        ACTIVATION.set(activation);
        Recording {
            tape_ptr: self.data_ptr(),
            activation,
            _not_send: PhantomData,
        }
    }

    /// Clears the tape and makes it the thread's active tape until the returned guard is dropped.
    pub fn record(&mut self) -> Recording<T> {
        assert!(
            Self::get_active().is_none(),
            "A tape is already active on this thread"
        );
        self.clear();
        self.resume()
    }
}

impl<T: Taped> TapeData<T> {
    #[inline]
    pub(crate) fn register_variable(&mut self) -> u32 {
        self.push_nullary()
    }

    #[inline]
    pub(crate) fn push_nullary(&mut self) -> u32 {
        if self.bounded && !self.fits(0) {
            return u32::MAX;
        }

        let slot = (self.statements.len() - 1) as u32;

        assert!(
            slot < Tape::<T>::MAX_VARIABLES,
            "Tape::push_nullary: a tape holds at most 2^30 variables"
        );
        // A statement is the offset its operands end at, held in 32 bits.
        let end = u32::try_from(self.operations.len())
            .expect("Tape::push_nullary: a tape holds at most 2^32 operands");
        self.statements.push(end);
        if self.branch != 0 {
            self.generations.push(self.branch);
        }
        slot
    }

    #[inline]
    pub(crate) fn push_unary_unit(&mut self, operand_slot: u32, neg: bool) -> u32 {
        if self.bounded && !self.fits(1) {
            return u32::MAX;
        }

        if operand_slot != u32::MAX {
            let flags = Tape::<T>::UNIT | if neg { Tape::<T>::NEG } else { 0 };
            self.operations.push(Operation {
                multiplier: T::zero(),
                slot: operand_slot | flags,
            });
        }
        self.push_nullary()
    }

    #[inline]
    pub(crate) fn push_binary_unit(&mut self, s1: u32, neg1: bool, s2: u32, neg2: bool) -> u32 {
        if self.bounded && !self.fits(2) {
            return u32::MAX;
        }

        let len = self.operations.len();
        self.operations.reserve(2);

        // SAFETY: two slots past `len` were reserved just above. Both writes
        // land inside them (the second overwrites the first when the first
        // operand is unrecorded), `Operation` is `Copy` so nothing is dropped,
        // and `set_len` counts only the slots that hold a recorded operand.
        unsafe {
            let p = self.operations.as_mut_ptr().add(len);
            let f1 = Tape::<T>::UNIT | if neg1 { Tape::<T>::NEG } else { 0 };
            let f2 = Tape::<T>::UNIT | if neg2 { Tape::<T>::NEG } else { 0 };
            p.write(Operation {
                multiplier: T::zero(),
                slot: s1 | f1,
            });
            let n1 = (s1 != u32::MAX) as usize;
            p.add(n1).write(Operation {
                multiplier: T::zero(),
                slot: s2 | f2,
            });
            let n = n1 + (s2 != u32::MAX) as usize;
            self.operations.set_len(len + n);
        }
        self.push_nullary()
    }

    #[inline]
    pub(crate) fn push_operands_unit_bounded(
        &mut self,
        n_max: usize,
        operands: impl IntoIterator<Item = (u32, bool)>,
    ) {
        if self.bounded && !self.fits(n_max) {
            return;
        }

        let len = self.operations.len();
        self.operations.reserve(n_max);
        let mut iter = operands.into_iter();

        // SAFETY: `n_max` slots past `len` were reserved just above and
        // `take(n_max)` bounds the writes to them. The buffer must not move
        // while the iterator is being pulled, so `operands` must not record
        // onto this tape; that is why this is crate-private, and every caller
        // passes an iterator that only reads values and slots.
        unsafe {
            let p = self.operations.as_mut_ptr().add(len);
            let mut written = 0usize;
            for (slot, neg) in iter.by_ref().take(n_max) {
                let flags = Tape::<T>::UNIT | if neg { Tape::<T>::NEG } else { 0 };
                p.add(written).write(Operation {
                    multiplier: T::zero(),
                    slot: slot | flags,
                });
                written += (slot != u32::MAX) as usize;
            }
            self.operations.set_len(len + written);
        }
        assert!(
            iter.next().is_none(),
            "push_operands_unit_bounded: iterator yielded more than n_max operands"
        );
    }

    #[inline]
    pub(crate) fn push_unary(&mut self, multiplier: T, operand_slot: u32) -> u32 {
        if self.bounded && !self.fits(1) {
            return u32::MAX;
        }

        if operand_slot != u32::MAX {
            self.operations.push(Operation {
                multiplier,
                slot: operand_slot,
            });
        }
        self.push_nullary()
    }

    #[inline]
    pub(crate) fn push_binary(&mut self, m1: T, s1: u32, m2: T, s2: u32) -> u32 {
        if self.bounded && !self.fits(2) {
            return u32::MAX;
        }

        let len = self.operations.len();
        self.operations.reserve(2);

        // SAFETY: two slots past `len` were reserved just above. Both writes
        // land inside them (the second overwrites the first when the first
        // operand is unrecorded), `Operation` is `Copy` so nothing is dropped,
        // and `set_len` counts only the slots that hold a recorded operand.
        unsafe {
            let p = self.operations.as_mut_ptr().add(len);
            p.write(Operation {
                multiplier: m1,
                slot: s1,
            });
            let n1 = (s1 != u32::MAX) as usize;
            p.add(n1).write(Operation {
                multiplier: m2,
                slot: s2,
            });
            let n = n1 + (s2 != u32::MAX) as usize;
            self.operations.set_len(len + n);
        }
        self.push_nullary()
    }

    #[inline]
    pub(crate) fn push_operands_bounded(
        &mut self,
        n_max: usize,
        operands: impl IntoIterator<Item = (T, u32)>,
    ) {
        if self.bounded && !self.fits(n_max) {
            return;
        }

        let len = self.operations.len();
        self.operations.reserve(n_max);
        let mut iter = operands.into_iter();

        // SAFETY: `n_max` slots past `len` were reserved just above and
        // `take(n_max)` bounds the writes to them. The buffer must not move
        // while the iterator is being pulled, so `operands` must not record
        // onto this tape; that is why this is crate-private, and every caller
        // passes an iterator that only reads values and slots.
        unsafe {
            let p = self.operations.as_mut_ptr().add(len);
            let mut written = 0usize;
            for (multiplier, slot) in iter.by_ref().take(n_max) {
                p.add(written).write(Operation { multiplier, slot });
                written += (slot != u32::MAX) as usize;
            }
            self.operations.set_len(len + written);
        }
        assert!(
            iter.next().is_none(),
            "push_operands_bounded: iterator yielded more than n_max operands"
        );
    }

    #[inline]
    pub(crate) fn end_statement(&mut self) -> u32 {
        self.push_nullary()
    }

    /// Discards everything recorded, keeping the allocated capacity.
    pub fn clear(&mut self) {
        self.statements.clear();
        self.statements.push(0);
        self.operations.clear();
        self.edge_tangents.clear();
        self.nested = false;
        self.derivatives.clear();
        self.epoch = fresh_id();
        self.branch = 0;
        self.generations.clear();
        self.shortfall = None;
    }

    /// Which recording this is: it changes each time the tape is cleared.
    #[inline]
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Reset owned seeds and accumulated adjoints without changing the graph,
    /// current handles or caller-owned directional buffers. Call before each
    /// independent sweep. Use clear instead to discard the whole recording.
    ///
    /// ```
    /// use helixrs::qad::{Tape,Adjoint};
    /// let mut t=Tape::<f64>::empty();
    /// let _recording=t.record();
    /// let x=Adjoint::independent(2.,&mut t);
    /// for (out,slope) in [(x*x,4.),(x+x,2.)] {
    ///     t.clear_adjoints();
    ///     out.set_adjoint(&mut t,1.);
    ///     t.sweep();
    ///     assert_eq!(x.adjoint(&t),slope);
    /// }
    /// ```
    pub fn clear_adjoints(&mut self) {
        self.derivatives.fill(T::zero());
    }

    /// Propagates the seeded adjoints backwards through the recording, leaving every variable's adjoint readable.
    pub fn sweep(&mut self) {
        let num_vars = self.variable_count() as usize;
        if self.derivatives.len() < num_vars {
            self.derivatives.resize(num_vars, T::zero());
        }
        self.sweep_impl();
    }

    /// Sweeps `n_dir` adjoint directions at once, with variable `slot`'s values at `derivs[slot * n_dir..][..n_dir]`.
    pub fn sweep_directions(&self, n_dir: usize, derivs: &mut [T]) {
        assert_eq!(
            derivs.len(),
            self.variable_count() as usize * n_dir,
            "sweep_directions: derivs.len() must equal variable_count * n_dir"
        );
        if n_dir == 0 {
            return;
        }

        let stmts = self.statements.as_slice();
        let mut i = stmts.len();
        while i > 1 {
            i -= 1;
            let op_end = stmts[i] as usize;
            let op_start = stmts[i - 1] as usize;
            if op_start == op_end {
                continue;
            }

            // Keep the slot opaque for code generation. Recheck both
            // kernel and whole-book timings before changing this hint.
            let lhs_slot = std::hint::black_box(i - 1);

            let split = lhs_slot * n_dir;
            let (below, from) = derivs.split_at_mut(split);
            let adj = &from[..n_dir];

            if adj.iter().all(|a| a.is_zero()) {
                continue;
            }

            for op in &self.operations[op_start..op_end] {
                let raw = op.slot;
                let base = (raw & Tape::<T>::SLOT_MASK) as usize * n_dir;
                let target = &mut below[base..base + n_dir];
                if raw & Tape::<T>::UNIT != 0 {
                    if raw & Tape::<T>::NEG != 0 {
                        for d in 0..n_dir {
                            target[d] -= adj[d];
                        }
                    } else {
                        for d in 0..n_dir {
                            target[d] += adj[d];
                        }
                    }
                } else {
                    let mult = op.multiplier;
                    for d in 0..n_dir {
                        target[d] += mult * adj[d];
                    }
                }
            }
        }
    }

    /// One scalar reverse sweep from variable `top` down, into `derivs`.
    ///
    /// `derivs` is indexed by variable and must reach `top`; the caller seeds
    /// `derivs[top]` and zeroes `derivs[..top]`, and nothing above `top` is
    /// read or written. Each operand's adjoint accumulates in the order a
    /// [`sweep_directions`](Self::sweep_directions) direction accumulates it, so
    /// the result is that direction's, bit for bit, wherever the other directions'
    /// zero adjoints met only finite multipliers.
    pub(crate) fn sweep_from(&self, top: usize, derivs: &mut [T]) {
        assert!(
            top < derivs.len() && top < self.variable_count() as usize,
            "sweep_from: the seeded variable must be recorded and in the buffer"
        );
        let stmts = self.statements.as_slice();
        // Variable `v` is statement `v + 1`, its operands
        // `stmts[v]..stmts[v + 1]`, as in `sweep_directions`.
        let mut i = top + 2;
        while i > 1 {
            i -= 1;
            let op_end = stmts[i] as usize;
            let op_start = stmts[i - 1] as usize;
            if op_start == op_end {
                continue;
            }
            let lhs_slot = i - 1;
            let adjoint = derivs[lhs_slot];
            if adjoint.is_zero() {
                continue;
            }
            for op in &self.operations[op_start..op_end] {
                let raw = op.slot;
                let target = &mut derivs[(raw & Tape::<T>::SLOT_MASK) as usize];
                if raw & Tape::<T>::UNIT != 0 {
                    if raw & Tape::<T>::NEG != 0 {
                        *target -= adjoint;
                    } else {
                        *target += adjoint;
                    }
                } else {
                    *target += op.multiplier * adjoint;
                }
            }
        }
    }

    /// [`sweep_from`](Self::sweep_from) over a recording made of segments,
    /// jumping each one no adjoint reached. `tops` are the earlier segments'
    /// last variables, ascending and below `top`: segment `k` is the
    /// variables above `tops[k - 1]` up to `tops[k]`.
    ///
    /// A statement's adjoint is non-zero only once a statement above it has
    /// written to it. So the walk keeps the lowest variable written above
    /// `tops[0]`, and while that is above a segment's top every adjoint in
    /// the segment is still zero — each of its statements would be skipped
    /// one at a time — and it goes straight to the next segment down. From
    /// `tops[0]` down it walks as `sweep_from` does. The result is
    /// `sweep_from`'s, bit for bit: only statements it would have skipped
    /// are left out.
    ///
    /// Returns the variables the walk left untouched: those above `tops[0]`
    /// and below the lowest one it wrote. A jumped segment is never written
    /// (a write into it would have reached it), and the segments it sweeps
    /// run down from the seed without a gap, so everything it wrote lies at
    /// or below `tops[0]` or in `lowest..=top`. Empty when there are no
    /// segments.
    pub(crate) fn sweep_from_segments(
        &self,
        top: usize,
        derivs: &mut [T],
        tops: &[usize],
    ) -> std::ops::Range<usize> {
        assert!(
            top < derivs.len() && top < self.variable_count() as usize,
            "sweep_from_segments: the seeded variable must be recorded and in the buffer"
        );
        debug_assert!(
            tops.windows(2).all(|w| w[0] < w[1]) && tops.last().is_none_or(|t| *t < top),
            "segment tops ascend below the seed"
        );
        let Some(&floor) = tops.first() else {
            self.sweep_span::<false>(top, 0, derivs, 0, &mut 0);
            return 0..0;
        };
        let mut lowest = top;
        // The seed's own segment, then each earlier one above `floor` that
        // an adjoint reached.
        self.sweep_span::<true>(top, tops[tops.len() - 1] + 1, derivs, floor, &mut lowest);
        for k in (1..tops.len()).rev() {
            if lowest <= tops[k] {
                self.sweep_span::<true>(tops[k], tops[k - 1] + 1, derivs, floor, &mut lowest);
            }
        }
        self.sweep_span::<false>(floor, 0, derivs, 0, &mut 0);
        floor + 1..lowest
    }

    /// [`sweep_from`](Self::sweep_from) over a recording made of segments,
    /// walking the seed's own segment, each earlier one an adjoint was
    /// written into, and the variables up to `tops[0]`. `tops` are as in
    /// [`sweep_from_segments`](Self::sweep_from_segments), and not empty.
    ///
    /// Where that walk goes through every segment between the seed and the
    /// lowest variable written, this one goes only to the segments written
    /// into, so a seed that reads one early segment (a curve resolved under
    /// the first trade of a block, say) does not pay for every segment
    /// between. A segment never written holds only zero adjoints, and each
    /// of its statements would be skipped one at a time, so the result is
    /// `sweep_from`'s, bit for bit.
    ///
    /// `reached` is cleared and left holding the earlier segments walked, as
    /// indices into `tops` (segment `k` is the variables above `tops[k - 1]`
    /// up to `tops[k]`): with the seed's own segment and the variables up to
    /// `tops[0]`, everything the sweep wrote.
    pub(crate) fn sweep_from_reached(
        &self,
        top: usize,
        derivs: &mut [T],
        tops: &[usize],
        reached: &mut Vec<usize>,
    ) {
        assert!(
            top < derivs.len() && top < self.variable_count() as usize,
            "sweep_from_reached: the seeded variable must be recorded and in the buffer"
        );
        debug_assert!(
            !tops.is_empty()
                && tops.windows(2).all(|w| w[0] < w[1])
                && tops.last().is_some_and(|t| *t < top),
            "segment tops ascend below the seed"
        );
        reached.clear();
        let floor = tops[0];
        // Segments still to walk, each once; the highest is always next,
        // because a statement writes only to variables below it.
        let mut pending: Vec<usize> = Vec::new();
        let mut hi = top;
        let mut lo = tops[tops.len() - 1] + 1;
        loop {
            self.sweep_span_reaching(hi, lo, derivs, floor, tops, &mut pending);
            let Some(at) = pending
                .iter()
                .enumerate()
                .max_by_key(|(_, k)| **k)
                .map(|(at, _)| at)
            else {
                break;
            };
            let k = pending.swap_remove(at);
            reached.push(k);
            hi = tops[k];
            lo = tops[k - 1] + 1;
        }
        self.sweep_span::<false>(floor, 0, derivs, 0, &mut 0);
    }

    /// The sweep over variables `hi` down to `lo`, both included, adding to
    /// `pending` the segment of every variable written above `floor` and
    /// below `lo`, once each.
    fn sweep_span_reaching(
        &self,
        hi: usize,
        lo: usize,
        derivs: &mut [T],
        floor: usize,
        tops: &[usize],
        pending: &mut Vec<usize>,
    ) {
        let stmts = self.statements.as_slice();
        let mut i = hi + 2;
        while i > lo + 1 {
            i -= 1;
            let op_end = stmts[i] as usize;
            let op_start = stmts[i - 1] as usize;
            if op_start == op_end {
                continue;
            }
            let adjoint = derivs[i - 1];
            if adjoint.is_zero() {
                continue;
            }
            for op in &self.operations[op_start..op_end] {
                let raw = op.slot;
                let at = (raw & Tape::<T>::SLOT_MASK) as usize;
                if at > floor && at < lo {
                    let k = tops.partition_point(|t| *t < at);
                    if !pending.contains(&k) {
                        pending.push(k);
                    }
                }
                let target = &mut derivs[at];
                if raw & Tape::<T>::UNIT != 0 {
                    if raw & Tape::<T>::NEG != 0 {
                        *target -= adjoint;
                    } else {
                        *target += adjoint;
                    }
                } else {
                    *target += op.multiplier * adjoint;
                }
            }
        }
    }

    /// The sweep over variables `hi` down to `lo`, both included; with
    /// `TRACK`, `lowest` is lowered to every variable above `floor` written.
    #[inline(always)]
    fn sweep_span<const TRACK: bool>(
        &self,
        hi: usize,
        lo: usize,
        derivs: &mut [T],
        floor: usize,
        lowest: &mut usize,
    ) {
        let stmts = self.statements.as_slice();
        // Variable `v` is statement `v + 1`, its operands
        // `stmts[v]..stmts[v + 1]`, as in `sweep_from`.
        let mut i = hi + 2;
        while i > lo + 1 {
            i -= 1;
            let op_end = stmts[i] as usize;
            let op_start = stmts[i - 1] as usize;
            if op_start == op_end {
                continue;
            }
            let adjoint = derivs[i - 1];
            if adjoint.is_zero() {
                continue;
            }
            for op in &self.operations[op_start..op_end] {
                let raw = op.slot;
                let at = (raw & Tape::<T>::SLOT_MASK) as usize;
                if TRACK && at > floor && at < *lowest {
                    *lowest = at;
                }
                let target = &mut derivs[at];
                if raw & Tape::<T>::UNIT != 0 {
                    if raw & Tape::<T>::NEG != 0 {
                        *target -= adjoint;
                    } else {
                        *target += adjoint;
                    }
                } else {
                    *target += op.multiplier * adjoint;
                }
            }
        }
    }

    fn sweep_impl(&mut self) {
        let stmts = self.statements.as_slice();
        let ops = self.operations.as_slice();
        let derivs = self.derivatives.as_mut_slice();

        assert!(
            derivs.len() >= stmts.len() - 1,
            "derivatives buffer must be materialized before the reverse sweep"
        );

        let mut i = stmts.len();
        let stop = 1;
        while i > stop {
            i -= 1;

            let op_end = unsafe { *stmts.get_unchecked(i) as usize };

            let op_start = unsafe { *stmts.get_unchecked(i - 1) as usize };

            if op_start == op_end {
                continue;
            }

            // Keep the slot opaque for code generation. Recheck both
            // kernel and whole-book timings before changing this hint.
            let lhs_slot = std::hint::black_box(i - 1);

            let adjoint = unsafe { *derivs.get_unchecked(lhs_slot) };

            if adjoint.is_zero() {
                continue;
            }

            for j in op_start..op_end {
                let op = unsafe { ops.get_unchecked(j) };
                let raw = op.slot;

                let slot = (raw & Tape::<T>::SLOT_MASK) as usize;
                let Some(d) = derivs.get_mut(slot) else {
                    stale_operand(slot)
                };

                if raw & Tape::<T>::UNIT != 0 {
                    if raw & Tape::<T>::NEG != 0 {
                        *d -= adjoint;
                    } else {
                        *d += adjoint;
                    }
                } else {
                    *d += op.multiplier * adjoint;
                }
            }
        }
    }

    /// Raw slots are local to the current recording. Prefer Adjoint::adjoint for ownership checks.
    /// The adjoint held for `slot`, zero if none has been set.
    pub fn adjoint(&self, slot: u32) -> T {
        assert!(slot < self.variable_count(), "invalid tape slot");
        self.derivatives
            .get(slot as usize)
            .copied()
            .unwrap_or_else(T::zero)
    }

    /// Sets the adjoint held for `slot`.
    pub fn set_adjoint(&mut self, slot: u32, value: T) {
        assert!(slot < self.variable_count(), "invalid tape slot");
        if slot as usize >= self.derivatives.len() {
            self.derivatives.resize(slot as usize + 1, T::zero());
        }
        self.derivatives[slot as usize] = value;
    }

    /// The number of variables recorded.
    pub fn variable_count(&self) -> u32 {
        (self.statements.len() - 1) as u32
    }

    /// The number of statements recorded.
    pub fn statement_count(&self) -> usize {
        self.statements.len() - 1
    }

    /// Live bytes for block sizing, independent of earlier recordings.
    pub(crate) fn recorded_bytes(&self) -> usize {
        self.statements.len() * std::mem::size_of::<u32>()
            + self.operations.len() * std::mem::size_of::<Operation<T>>()
            + self.derivatives.len() * std::mem::size_of::<T>()
    }

    /// The bytes of capacity the tape's buffers hold.
    pub fn memory_bytes(&self) -> usize {
        self.statements.capacity() * std::mem::size_of::<u32>()
            + self.generations.capacity() * size_of::<u64>()
            + self.edge_tangents.capacity() * size_of::<f64>()
            + self.operations.capacity() * std::mem::size_of::<Operation<T>>()
            + self.derivatives.capacity() * std::mem::size_of::<T>()
    }
}

#[cold]
#[inline(never)]
fn stale_operand(slot: usize) -> ! {
    panic!(
        "Tape: operand slot {slot} is not on this recording \
         (an Adjoint from an earlier recording was reused?)"
    )
}

impl<T: Taped> Drop for Tape<T> {
    fn drop(&mut self) {
        self.deactivate();
        // SAFETY: `data` came from `Box::into_raw` in `with_capacity`, is freed
        // nowhere else, and the thread-local copy was cleared just above.
        drop(unsafe { Box::from_raw(self.data.as_ptr()) });
    }
}

/// The guard for an active recording: dropping it stops the tape recording on this thread.
pub struct Recording<T: Taped> {
    tape_ptr: *mut TapeData<T>,
    activation: u64,
    _not_send: PhantomData<*mut ()>,
}

impl<T: Taped> Drop for Recording<T> {
    fn drop(&mut self) {
        if ACTIVATION.get() == self.activation && Tape::<T>::get_active() == Some(self.tape_ptr) {
            T::set_active(ptr::null_mut());
        }
    }
}

// A tape is neither `Send` nor `Sync`: this stops compiling the day it becomes
// either, because the inference below then has two candidates.
const _: fn() = || {
    trait AmbiguousIfSend<A> {
        fn probe() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
    trait AmbiguousIfSync<A> {
        fn probe() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
    let _ = <Tape<f64> as AmbiguousIfSend<_>>::probe;
    let _ = <Tape<f64> as AmbiguousIfSync<_>>::probe;
};

use crate::qad::{Adjoint, FirstOrderForward};
impl TapeData<f64> {
    /// Keep the ordinary graph layout, with one additional scalar per active edge.
    pub(crate) fn curved<const N: usize>(
        value: f64,
        edges: [(Adjoint<f64>, FirstOrderForward<f64>); N],
    ) -> Adjoint<f64> {
        let slots = edges.map(|(input, _)| input.slot());
        if slots.iter().all(|s| *s == u32::MAX) {
            return Adjoint::constant(value);
        }
        let ptr = Tape::<f64>::get_active().expect("curvature requires active recording");
        // SAFETY: all slots were validated above. No iterator below accesses the
        // active tape while this private reborrow is held.
        let tape = unsafe { &mut *ptr };
        assert!(tape.nested, "curvature handle outside its evaluation");
        for (slot, (_, weight)) in slots.into_iter().zip(edges) {
            if slot != u32::MAX {
                tape.operations.push(Operation {
                    slot,
                    multiplier: weight.value(),
                });
                tape.edge_tangents.push(weight.first_derivative());
            }
        }
        let slot = tape.push_nullary();
        Adjoint::recorded(value, slot, tape)
    }

    pub(crate) fn start_nested(&mut self) {
        self.nested = true;
    }

    pub(crate) fn curvature_sweep(&self, output: Adjoint<f64>) -> Vec<FirstOrderForward<f64>> {
        let mut bars = vec![FirstOrderForward::constant(0.); self.statement_count()];
        if !output.is_recorded() {
            return bars;
        }
        assert_eq!(
            self.edge_tangents.len(),
            self.operations.len(),
            "mixed active arithmetic in curvature evaluation"
        );
        bars[output.slot() as usize] = FirstOrderForward::constant(1.);
        for (i, bounds) in self.statements.windows(2).enumerate().rev() {
            let bar = bars[i];
            if bar.value() == 0. && bar.first_derivative() == 0. {
                continue;
            }
            for j in bounds[0] as usize..bounds[1] as usize {
                let op = self.operations[j];
                let weight =
                    FirstOrderForward::with_derivative(op.multiplier, self.edge_tangents[j]);
                bars[op.slot as usize] += bar * weight;
            }
        }
        bars
    }
}
#[path = "bounded.rs"]
mod bounded;
