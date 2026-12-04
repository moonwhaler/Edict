//! Wall-clock benchmarks of the live-preview hot path: evaluate + plan.
//! Budget (see the plan): 100k items in about 150 ms on an 8-core desktop.

#![allow(clippy::unwrap_used)]

mod common;

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use edict_engine::plan;
use edict_engine::steps::Batch;

const N: usize = 100_000;

fn benches(c: &mut Criterion) {
    let recipe = common::recipe();
    let items = common::items(N);
    let fs = common::fake_fs(N);
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let cands = edict_engine::evaluate(&items, &recipe, &batch).candidates;
    assert!(cands.iter().all(|c| c.target.is_ok()));

    let mut g = c.benchmark_group("preview_100k");
    g.sample_size(10);
    g.bench_function("evaluate", |b| b.iter(|| black_box(edict_engine::evaluate(&items, &recipe, &batch))));
    g.bench_function("plan", |b| b.iter(|| black_box(plan::build(&fs, &cands))));
    g.bench_function("evaluate_and_plan", |b| {
        b.iter(|| {
            let c = edict_engine::evaluate(&items, &recipe, &batch).candidates;
            black_box(plan::build(&fs, &c))
        })
    });
    g.finish();
}

criterion_group!(group, benches);
criterion_main!(group);
