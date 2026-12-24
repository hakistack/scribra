//! Native stack protection shared by the parser and the interpreter.
//!
//! Recursive descent parsing and tree-walking evaluation recurse on the
//! native stack. On native targets every recursion point goes through
//! [`grow`], which switches to a fresh heap-allocated stack segment when the
//! current one runs low (via the `stacker` crate), so a render is safe on
//! any thread regardless of its stack size. Logical depth counters (the
//! parser's depth limit, the interpreter's recursion limit and native depth
//! budget) bound how much stack can be allocated in total.
//!
//! On `wasm` targets stack switching is unavailable: [`grow`] calls the
//! closure directly and callers fall back to an address-based budget
//! measured with [`marker`] (see ADR 0014).

/// Remaining stack below which [`grow`] switches to a new segment.
pub const RED_ZONE: usize = 256 * 1024;

/// Size of each new stack segment allocated by [`grow`].
pub const SEGMENT_SIZE: usize = 4 * 1024 * 1024;

/// Remaining stack below which dropping a tree moves to a new segment
/// ([`grow_to_drop`]).
///
/// Larger than [`RED_ZONE`]: the check runs once per block, and the
/// expressions between two blocks (at most
/// [`HARD_DEPTH_LIMIT`](crate::parser::HARD_DEPTH_LIMIT) levels) are dropped
/// without checks.
#[cfg(not(target_family = "wasm"))]
const DROP_RED_ZONE: usize = 1024 * 1024;

/// Whether [`grow`] can extend the stack on this target.
pub const CAN_GROW: bool = cfg!(not(target_family = "wasm"));

/// Runs `f`, first moving to a new stack segment if less than
/// [`RED_ZONE`] bytes of stack remain.
#[inline(always)]
pub fn grow<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(not(target_family = "wasm"))]
    {
        stacker::maybe_grow(RED_ZONE, SEGMENT_SIZE, f)
    }
    #[cfg(target_family = "wasm")]
    {
        f()
    }
}

/// [`grow`] for dropping a syntax tree: the drop of nested nodes is
/// recursive, with several native frames per level.
pub(crate) fn grow_to_drop(f: impl FnOnce()) {
    #[cfg(not(target_family = "wasm"))]
    {
        stacker::maybe_grow(DROP_RED_ZONE, SEGMENT_SIZE, f);
    }
    #[cfg(target_family = "wasm")]
    {
        f();
    }
}

/// An approximate address of the current stack frame (used for the
/// address-based budget where [`grow`] cannot extend the stack).
#[inline(always)]
pub fn marker() -> usize {
    let marker = 0u8;
    std::hint::black_box(std::ptr::addr_of!(marker)) as usize
}
