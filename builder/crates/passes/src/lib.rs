//! Transformations of the mid IR, between the semantics ([`sem`](../sem)) and the LLVM IR writer, in the order
//! the lifter runs them:
//!
//! - [`polls_on_cycles`]: polls only on the edges that close a loop;
//! - [`share_marks`]: the page marks of stores through one value of a base register share one mark, in a block and
//!   where every way on from it makes another;
//! - [`simplify`]: the guest state's reads and writes forwarded and the dead ones removed, so that LLVM has much
//!   less to read;
//! - [`split()`]: a function too big for the compiler cut into pieces at block boundaries.

mod marks;
mod polls;
mod simplify;
mod split;

pub use marks::{MarkStats, share_marks};
pub use polls::polls_on_cycles;
pub use simplify::{SimplifyStats, dead_values, dead_writes, forward, share_pure, simplify};
pub use split::{BACK_WEIGHT, SYNC_WEIGHT, SplitOptions, cost, split, split_for_unit};

#[cfg(test)]
mod tests;
