//! Helper to calibrate the instruction limit in benches/instructions.rs:
//!
//!   RAYON_NUM_THREADS=1 PERF_PROBE=0 perf stat -e instructions:u cargo test --release --test perf_probe -- --ignored
//!   RAYON_NUM_THREADS=1 PERF_PROBE=1 perf stat -e instructions:u cargo test --release --test perf_probe -- --ignored
//!
//! The difference is the cost of evaluate + plan for the benchmark size.

#![allow(clippy::unwrap_used)]

#[path = "../benches/common/mod.rs"]
mod common;

#[test]
#[ignore = "manual calibration helper"]
fn calibrate() {
    const N: usize = 20_000;
    let items = common::items(N);
    let recipe = common::recipe();
    let fs = common::fake_fs(N);
    if std::env::var("PERF_PROBE").as_deref() == Ok("1") {
        let batch = edict_engine::steps::Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        let cands = edict_engine::evaluate(&items, &recipe, &batch).candidates;
        let plan = edict_engine::plan::build(&fs, &cands);
        assert!(plan.is_clean());
        std::hint::black_box(plan);
    }
}
