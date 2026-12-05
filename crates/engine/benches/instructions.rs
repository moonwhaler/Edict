//! CI performance gate: instruction counts under Callgrind (gungraun), which
//! are stable on shared runners where wall-clock time is not. Single-threaded
//! (RAYON_NUM_THREADS=1) so scheduling does not add noise.
//!
//! The hard limit was calibrated with `perf stat -e instructions:u` (see
//! `calibrate` in tests/perf_probe.rs) plus 30 % headroom. If a change
//! legitimately costs more, re-measure and raise it in the same commit.

#![allow(clippy::unwrap_used)]

mod common;

use std::hint::black_box;

use edict_engine::Item;
use edict_engine::fs::FakeFs;
use edict_engine::plan::{self, Candidate};
use edict_engine::recipe::Recipe;
use edict_engine::steps::Batch;
use gungraun::prelude::*;
use gungraun::{Callgrind, EventKind};

const N: usize = 20_000;
/// Instruction ceiling for evaluate + plan of N items: measured 1.55e9 with
/// `perf stat -e instructions:u` on 2026-12-04, plus 30 % headroom.
const IR_LIMIT: u64 = 2_000_000_000;

struct Fixture {
    items: Vec<Item>,
    recipe: Recipe,
    fs: FakeFs,
}

fn setup() -> Fixture {
    Fixture { items: common::items(N), recipe: common::recipe(), fs: common::fake_fs(N) }
}

#[library_benchmark]
#[bench::reference(setup = setup)]
fn evaluate_and_plan(f: Fixture) -> usize {
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let cands: Vec<Candidate> = edict_engine::evaluate(&f.items, &f.recipe, &batch).candidates;
    black_box(plan::build(&f.fs, &cands).ops.len())
}

library_benchmark_group!(name = preview, benchmarks = [evaluate_and_plan]);

main!(
    config = LibraryBenchmarkConfig::default()
        .env("RAYON_NUM_THREADS", "1")
        .tool(Callgrind::default().hard_limits([(EventKind::Ir, IR_LIMIT)])),
    library_benchmark_groups = preview
);
