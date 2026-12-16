//! Where the fitter's time goes, pass by pass, for `examples/bench.rs`.
//!
//! Compiled in only with the `stage-timing` feature. Without it every call
//! here is empty and the fitter is exactly what it would be without them.
//! The clock is a switch, not a stack of spans: time is charged to whichever
//! pass was switched to last, on the thread that is fitting.

/// The passes time is charged to, in the order they run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pass {
    /// Not in the fitter.
    Outside,
    /// Cleaning the polylines, the vertex grid and the ring's prefix sums.
    Setup,
    /// The tolerance at every vertex: how thick the stroke is there.
    Thickness,
    /// Corners and lines (`structure`).
    Structure,
    /// Settling the knots and checking the lines against the invariant.
    Knots,
    /// Least-squares cubics between the knots, extrema found on the polyline.
    Curves,
    /// Cutting cubics at the extrema left inside them.
    Extrema,
    /// Taking out the knots the outline can do without.
    Merge,
}

/// The passes that are timed, for a table's header.
pub const PASSES: [Pass; 7] =
    [Pass::Setup, Pass::Thickness, Pass::Structure, Pass::Knots, Pass::Curves, Pass::Extrema, Pass::Merge];

#[cfg(feature = "stage-timing")]
mod on {
    use super::Pass;
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    thread_local! {
        static NOW: Cell<(Pass, Option<Instant>)> = const { Cell::new((Pass::Outside, None)) };
        static SPENT: Cell<[Duration; 8]> = const { Cell::new([Duration::ZERO; 8]) };
    }

    pub fn switch(to: Pass) -> Pass {
        let at = Instant::now();
        let (was, since) = NOW.replace((to, Some(at)));
        if let Some(since) = since {
            let mut spent = SPENT.get();
            spent[was as usize] += at - since;
            SPENT.set(spent);
        }
        was
    }

    pub fn take() -> [Duration; 8] {
        switch(NOW.get().0);
        SPENT.replace([Duration::ZERO; 8])
    }
}

/// Charge the time from here on to `to`. Returns the pass that was running.
#[inline(always)]
pub(super) fn switch(to: Pass) -> Pass {
    #[cfg(feature = "stage-timing")]
    return on::switch(to);
    #[cfg(not(feature = "stage-timing"))]
    to
}

/// The time this thread has spent in each pass since the last call, indexed
/// by `Pass as usize`.
#[cfg(feature = "stage-timing")]
pub fn take() -> [std::time::Duration; 8] {
    on::take()
}
