pub mod bjerksund_stensland;
pub mod bsm;
pub mod crr;
pub mod leisen_reimer;

use core::cell::RefCell;

pub(crate) const EPSILON: f64 = 1e-12;

thread_local! {
    static TREE_SCRATCH: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
}

/// Executes `f` with a zero-initialized or caller-populated scratch buffer of length `len`,
/// using a stack array for `len <= 513` (zero heap allocation, zero TLS lookup) and a
/// thread-local reusable vector above 512 tree steps.
#[inline]
pub(crate) fn with_tree_scratch<R>(len: usize, f: impl FnOnce(&mut [f64]) -> R) -> R {
    if len <= 513 {
        let mut stack_buf = [0.0_f64; 513];
        f(&mut stack_buf[..len])
    } else {
        TREE_SCRATCH.with(|cell| {
            let mut vec = cell.borrow_mut();
            if vec.len() < len {
                vec.resize(len, 0.0);
            }
            f(&mut vec[..len])
        })
    }
}

/// Validates core pricing inputs before invoking any model.
#[inline]
pub(crate) fn inputs_valid(s: f64, k: f64, t: f64, r: f64, q: f64, sigma: f64) -> bool {
    s.is_finite()
        && k.is_finite()
        && t.is_finite()
        && r.is_finite()
        && q.is_finite()
        && sigma.is_finite()
        && s > 0.0
        && k > 0.0
        && t >= 0.0
        && sigma >= 0.0
}
