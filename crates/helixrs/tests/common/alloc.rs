//! The suite's allocator: the system allocator with a per-thread count, so a
//! test can say what a valuation or a curve lift allocates, exactly rather than
//! timed. One crate has one `#[global_allocator]`, so it lives here and the
//! tests that count (`allocation_budget`, `interpolation_cost`) read it.
//!
//! Counted **per thread**, not process-wide: the harness runs tests
//! concurrently, and a global counter would measure whatever the other tests
//! happened to be doing inside the window. `const`-initialised thread-local
//! state does not itself allocate, so reading it from inside the allocator
//! cannot recurse.

// A global allocator is an unsafe trait to implement.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: every method forwards to the system allocator unchanged. The counter
// is a thread-local increment that cannot allocate (const-initialised TLS) and
// has no bearing on the allocation itself; `try_with` tolerates the window
// during thread teardown when the TLS is already destroyed.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Allocations made on this thread while running `f`.
pub fn allocations_during<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ALLOCATIONS.with(Cell::get);
    let out = f();
    let after = ALLOCATIONS.with(Cell::get);
    (out, after - before)
}
