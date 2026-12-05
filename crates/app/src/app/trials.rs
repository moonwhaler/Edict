//! "Solves N": each fix that changes the recipe or a setting is tried on a
//! copy in the background, one after the other, on a worker of its own so
//! the real preview never waits. Leaving files out needs no trial.

use edict_engine::plan::RowStatus;

use super::*;
use crate::fixes::{self, Fix};

struct Trial {
    serial: u64,
    group: usize,
    fix: usize,
    job: Box<Job>,
}

#[derive(Default)]
pub(super) struct Trials {
    queue: std::collections::VecDeque<Trial>,
    /// (serial, group, fix) of the trial the worker is on.
    running: Option<(u64, usize, usize)>,
    serial: u64,
    /// The fix lists the panel shows, to fill in the counts.
    pub(super) offers: Vec<Rc<VecModel<FixOffer>>>,
}

/// Files that have a problem in `p` (left-out files don't count).
fn troubled(p: &crate::worker::Preview) -> HashSet<&Path> {
    p.plan
        .rows
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            matches!(r.status, RowStatus::Problems { .. }) && !p.excluded.get(*i).copied().unwrap_or(false)
        })
        .map(|(_, r)| r.source.as_path())
        .collect()
}

/// What a fix does: how many of the group's `files` are without a problem
/// in the trial, and how many files got a problem they didn't have `now`.
pub(super) fn tally(files: &[PathBuf], now: &crate::worker::Preview, trial: &crate::worker::Preview) -> (i32, i32) {
    let (before, after) = (troubled(now), troubled(trial));
    let solved = files.iter().filter(|f| !after.contains(f.as_path())).count();
    let fresh = after.iter().filter(|f| !before.contains(*f)).count();
    (solved as i32, fresh as i32)
}

impl Ctx {
    /// The preview job as it would be after `fix`; `None` for fixes that
    /// need no trial or can't be applied.
    pub(super) fn trial_job(&self, fix: &Fix, serial: u64) -> Option<Job> {
        let st = self.st.borrow();
        let mut recipe = st.recipe.clone();
        let (mut policy_id, mut portable) = (st.settings.policy, st.settings.portable);
        match fix {
            Fix::Suffix => policy_id = 2,
            Fix::PortableOff => portable = false,
            Fix::Exclude | Fix::Drop | Fix::Rescan | Fix::GoToStep { .. } => return None,
            other => {
                fixes::apply_to_recipe(other, &mut recipe)?;
            }
        }
        Some(Job {
            generation: serial,
            inputs: Arc::new(st.inputs.clone()),
            recipe: Arc::new(recipe),
            params: st.params.clone(),
            policy: policy(policy_id),
            rules: if portable { NameRules::Portable } else { NameRules::CurrentOs },
            excluded: Arc::new(st.excluded.clone()),
            removed: Arc::new(st.removed.clone()),
            manual: Arc::new(st.manual.clone()),
            rescan: false,
            focus: None,
            stop_after: None,
        })
    }

    /// Queues a trial for every fix on show. Called when the panel opens and
    /// whenever its groups change while it is open.
    pub(super) fn start_trials(&self) {
        let groups: Vec<(usize, Vec<Fix>)> =
            self.st.borrow().problem_groups.iter().map(|(files, fixes)| (files.len(), fixes.clone())).collect();
        let mut queue = std::collections::VecDeque::new();
        for (g, (size, fixes)) in groups.iter().enumerate() {
            for (f, fix) in fixes.iter().enumerate() {
                if matches!(fix, Fix::Exclude | Fix::Drop) {
                    // Leaving files out solves exactly those files.
                    self.show_tally(g, f, *size as i32, 0);
                    continue;
                }
                let serial = {
                    let mut st = self.st.borrow_mut();
                    st.trials.serial += 1;
                    st.trials.serial
                };
                if let Some(job) = self.trial_job(fix, serial) {
                    queue.push_back(Trial { serial, group: g, fix: f, job: Box::new(job) });
                }
            }
        }
        {
            let mut st = self.st.borrow_mut();
            st.trials.queue = queue;
            st.trials.running = None;
        }
        self.next_trial();
    }

    fn next_trial(&self) {
        let next = {
            let mut st = self.st.borrow_mut();
            let next = st.trials.queue.pop_front();
            st.trials.running = next.as_ref().map(|t| (t.serial, t.group, t.fix));
            next
        };
        if let Some(t) = next {
            self.trials.submit(*t.job);
        }
    }

    /// A trial's preview arrived from the trial worker.
    pub(super) fn on_trial(&self, trial: crate::worker::Preview) {
        let Some((serial, group, fix)) = self.st.borrow().trials.running else { return };
        if serial != trial.generation {
            return; // of an older panel state
        }
        if let Some(now) = self.model.latest() {
            let files = self.st.borrow().problem_groups.get(group).map(|(files, _)| files.clone()).unwrap_or_default();
            let (solved, fresh) = tally(&files, &now, &trial);
            self.show_tally(group, fix, solved, fresh);
        }
        self.next_trial();
    }

    fn show_tally(&self, group: usize, fix: usize, solved: i32, fresh: i32) {
        let st = self.st.borrow();
        let Some(model) = st.trials.offers.get(group) else { return };
        if let Some(mut offer) = model.row_data(fix) {
            offer.solved = solved;
            offer.fresh = fresh;
            model.set_row_data(fix, offer);
        }
    }
}
