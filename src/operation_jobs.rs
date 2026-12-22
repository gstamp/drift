//! Background file-operation jobs: live progress, cancellation, queueing, and
//! the timing rules that decide when the progress card and pill are visible.
//!
//! Workers run one at a time. A job that starts while another runs waits in
//! the queue instead of being refused. Progress travels from the Windows Shell
//! sink to the UI through a shared [`ProgressHandle`]; the UI samples it on
//! the backend poll and redraws only when something visible changed, so the
//! Shell's thousands of updates per second never cause a redraw each.
use crate::file_history::HistoryId;
use crate::file_operations::{Completion, ConflictQuestion, ReportCounts};
use crate::fs::{ConflictChoice, ConflictResolution};
use crate::operation_recovery::OperationDetails;
use crate::panels::PanelId;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Jobs that finish sooner than this show no card at all.
pub(crate) const CARD_DELAY: Duration = Duration::from_millis(150);
/// A card that is still running after this long shrinks into the pill.
pub(crate) const CARD_COLLAPSE: Duration = Duration::from_secs(2);
/// A finished job's card stays briefly to show its outcome.
const CARD_LINGER: Duration = Duration::from_millis(1200);
/// A successful job that reached the pill shows its result for this long.
const DONE_FLASH: Duration = Duration::from_secs(4);
/// How long a hidden card keeps rendering while it fades out.
const CARD_FADE: Duration = Duration::from_millis(400);
/// Finished jobs kept for the Operations list.
const HISTORY_LIMIT: usize = 20;
/// [`ProgressHandle::expect_unknown_batches`].
const UNKNOWN_BATCHES: u32 = u32::MAX;

/// The low half of [`ProgressInner::batch_progress`] when no total is known.
const NO_RATIO: u32 = u32::MAX;
/// Fixed-point scale of a batch's completed share.
const RATIO_SCALE: u64 = 1 << 30;

struct ProgressInner {
    /// Batches started (high 32 bits) and the current batch's completed share
    /// (low 32 bits, scaled by [`RATIO_SCALE`], or [`NO_RATIO`]). One word, so
    /// the UI never reads one batch's count with another batch's share.
    batch_progress: AtomicU64,
    /// Shell batches the job expects, when it knows (0 means one).
    expected_batches: AtomicU32,
    cancel: AtomicBool,
    cancellable: AtomicBool,
    /// When the worker finished, which can be up to one poll before the UI hears.
    finished: OnceLock<Instant>,
    /// The Drift window that owns any Shell prompt the job raises. Zero when unknown.
    owner: usize,
    /// Item counts from work that counts its own items, such as a permanent
    /// delete: [`ITEMS_NONE`], [`ITEMS_COUNTING`] or [`ITEMS_PROGRESS`].
    item_phase: AtomicU8,
    items_done: AtomicU64,
    items_total: AtomicU64,
}

const ITEMS_NONE: u8 = 0;
const ITEMS_COUNTING: u8 = 1;
const ITEMS_PROGRESS: u8 = 2;
const ITEMS_OPEN: u8 = 3;

/// What a job that counts its own items has done so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemCount {
    /// Still finding out how much there is to do.
    Counting(u64),
    Progress {
        done: u64,
        total: u64,
    },
    /// Done so far when the total turned out wrong, such as a folder that
    /// grew after the listing counted it.
    Open(u64),
}

impl Default for ProgressInner {
    fn default() -> Self {
        Self {
            batch_progress: AtomicU64::new(u64::from(NO_RATIO)),
            expected_batches: AtomicU32::new(0),
            cancel: AtomicBool::new(false),
            cancellable: AtomicBool::new(false),
            finished: OnceLock::new(),
            owner: 0,
            item_phase: AtomicU8::new(ITEMS_NONE),
            items_done: AtomicU64::new(0),
            items_total: AtomicU64::new(0),
        }
    }
}

/// Shared between a worker and the UI. Cloning shares the same job.
#[derive(Clone, Default)]
pub(crate) struct ProgressHandle(Arc<ProgressInner>);

impl ProgressHandle {
    pub(crate) fn new(owner: usize) -> Self {
        Self(Arc::new(ProgressInner {
            owner,
            ..ProgressInner::default()
        }))
    }

    /// Record the Shell's unitless counters for the current batch. Only the
    /// worker writes, so reading the batch count back here is race-free.
    pub(crate) fn report(&self, so_far: u64, total: u64) {
        let ratio = (so_far.min(total) * RATIO_SCALE)
            .checked_div(total)
            .map_or(NO_RATIO, |ratio| ratio as u32);
        let batches = self.0.batch_progress.load(Ordering::Relaxed) >> 32;
        self.0
            .batch_progress
            .store((batches << 32) | u64::from(ratio), Ordering::Relaxed);
    }

    /// The job is counting what it will do and has found `found` items.
    pub(crate) fn report_found(&self, found: u64) {
        self.0.items_total.store(found, Ordering::Relaxed);
        self.0.item_phase.store(ITEMS_COUNTING, Ordering::Relaxed);
    }

    /// The job has finished `done` of `total` items. Also sets the share.
    pub(crate) fn report_items(&self, done: u64, total: u64) {
        self.0.items_done.store(done, Ordering::Relaxed);
        self.0.items_total.store(total, Ordering::Relaxed);
        self.0.item_phase.store(ITEMS_PROGRESS, Ordering::Relaxed);
        self.report(done, total);
    }

    /// The job has finished `done` items and no longer knows how many remain.
    /// The bar turns indeterminate instead of sitting at 100%.
    pub(crate) fn report_items_open(&self, done: u64) {
        self.0.items_done.store(done, Ordering::Relaxed);
        self.0.item_phase.store(ITEMS_OPEN, Ordering::Relaxed);
        self.report(done, 0);
    }

    /// Item counts, for work that reports them.
    pub(crate) fn items(&self) -> Option<ItemCount> {
        let total = self.0.items_total.load(Ordering::Relaxed);
        match self.0.item_phase.load(Ordering::Relaxed) {
            ITEMS_COUNTING => Some(ItemCount::Counting(total)),
            ITEMS_PROGRESS => Some(ItemCount::Progress {
                done: self.0.items_done.load(Ordering::Relaxed),
                total,
            }),
            ITEMS_OPEN => Some(ItemCount::Open(self.0.items_done.load(Ordering::Relaxed))),
            _ => None,
        }
    }

    /// A job that runs several Shell calls says how many, so progress spans
    /// all of them instead of restarting at zero for each. A job already
    /// marked as having an unknown number keeps that.
    pub(crate) fn expect_batches(&self, batches: usize) {
        let _ =
            self.0
                .expected_batches
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                    (current != UNKNOWN_BATCHES).then_some(batches.max(1) as u32)
                });
    }

    /// A job whose number of Shell calls is not known ahead shows indeterminate
    /// progress and stays cancellable between calls.
    pub(crate) fn expect_unknown_batches(&self) {
        self.0
            .expected_batches
            .store(UNKNOWN_BATCHES, Ordering::Relaxed);
        self.mark_cancellable();
    }

    /// A Shell call starts; its share starts unknown.
    pub(crate) fn begin_batch(&self) {
        let batches = self.0.batch_progress.load(Ordering::Relaxed) >> 32;
        self.0.batch_progress.store(
            ((batches + 1) << 32) | u64::from(NO_RATIO),
            Ordering::Relaxed,
        );
    }

    fn batches_started(&self) -> u64 {
        self.0.batch_progress.load(Ordering::Relaxed) >> 32
    }

    /// Completed share of the whole job. `None` until the Shell reports a
    /// total, or when the job ran more Shell calls than it announced, since
    /// a single call's counters would then misstate the whole.
    pub(crate) fn fraction(&self) -> Option<f32> {
        let snapshot = self.0.batch_progress.load(Ordering::Relaxed);
        let ratio = snapshot as u32;
        if ratio == NO_RATIO {
            return None;
        }
        let expected = self.0.expected_batches.load(Ordering::Relaxed).max(1);
        let started = (snapshot >> 32).max(1);
        if expected == UNKNOWN_BATCHES || started > u64::from(expected) {
            return None;
        }
        let batch = f64::from(ratio) / RATIO_SCALE as f64;
        Some((((started - 1) as f64 + batch) / f64::from(expected)) as f32)
    }

    /// Whether the batch that just ran was the last one announced.
    pub(crate) fn in_last_batch(&self) -> bool {
        let expected = self.0.expected_batches.load(Ordering::Relaxed).max(1);
        expected != UNKNOWN_BATCHES && self.batches_started() >= u64::from(expected)
    }

    pub(crate) fn mark_finished(&self, at: Instant) {
        let _ = self.0.finished.set(at);
    }

    fn finished_at(&self) -> Option<Instant> {
        self.0.finished.get().copied()
    }

    pub(crate) fn request_cancel(&self) {
        self.0.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn cancel_requested(&self) -> bool {
        self.0.cancel.load(Ordering::Relaxed)
    }

    /// Called by a worker that will honour [`Self::cancel_requested`].
    pub(crate) fn mark_cancellable(&self) {
        self.0.cancellable.store(true, Ordering::Relaxed);
    }

    pub(crate) fn cancellable(&self) -> bool {
        self.0.cancellable.load(Ordering::Relaxed)
    }

    /// Called when the worker passes its last point that honours cancel.
    pub(crate) fn clear_cancellable(&self) {
        self.0.cancellable.store(false, Ordering::Relaxed);
    }

    pub(crate) fn owner(&self) -> usize {
        self.0.owner
    }
}

thread_local! {
    static CURRENT: RefCell<Option<ProgressHandle>> = const { RefCell::new(None) };
}

/// Run `work` with `handle` as this thread's job progress, so filesystem
/// adapters can report progress and honour cancel without new parameters.
/// Work run this way is shown by Drift, so adapters hide the Shell's own
/// progress window.
pub(crate) fn run_with<R>(handle: ProgressHandle, work: impl FnOnce() -> R) -> R {
    CURRENT.with(|current| *current.borrow_mut() = Some(handle));
    let result = work();
    CURRENT.with(|current| *current.borrow_mut() = None);
    result
}

/// The progress handle of the job running on this thread, if any.
pub(crate) fn current() -> Option<ProgressHandle> {
    CURRENT.with(|current| current.borrow().clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Outcome {
    Succeeded,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum JobState {
    Queued,
    Running,
    /// Stopped before changing anything until the user answers its question.
    /// Other jobs run meanwhile.
    NeedsAnswer,
    Finished(Outcome),
}

/// A paused Move's name-clash question and the answers given so far.
pub(crate) struct ConflictPrompt {
    pub(crate) question: ConflictQuestion,
    /// The clash being asked about when answering one at a time.
    pub(crate) current: usize,
    /// One answer covers every remaining clash.
    pub(crate) apply_to_all: bool,
    answers: ConflictResolution,
}

impl ConflictPrompt {
    pub(crate) fn remaining(&self) -> usize {
        self.question.clashes.len() - self.current
    }
}

pub(crate) type Work = Box<dyn FnOnce() -> Completion + Send>;

/// How a job describes itself and where its card appears.
pub(crate) struct JobSpec {
    /// Present-tense label, for example "Copying 3 items".
    pub(crate) title: String,
    /// Where the work goes, for example "to Backup".
    pub(crate) detail: String,
    /// The panel whose card shows this job.
    pub(crate) panel: Option<PanelId>,
    /// Identifies the work (kind, paths, destination). A submission whose key
    /// matches a job that is still waiting or running is a repeat and is dropped.
    pub(crate) key: Option<u64>,
    /// The paths the job reads.
    pub(crate) sources: Vec<std::path::PathBuf>,
    /// The job moves or recycles its sources, so no other waiting or running
    /// job may use them.
    pub(crate) takes_sources: bool,
}

/// Why a submission was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The same work is already waiting or running.
    Repeat,
    /// Its paths are being moved or recycled by work still waiting or running.
    SourcesInUse,
}

/// A key for [`JobSpec::key`] from anything that identifies the work.
pub(crate) fn job_key(parts: impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

pub(crate) struct Job {
    pub(crate) id: u64,
    pub(crate) spec: JobSpec,
    pub(crate) state: JobState,
    pub(crate) progress: ProgressHandle,
    pub(crate) queued_at: Instant,
    pub(crate) started_at: Option<Instant>,
    pub(crate) finished_at: Option<Instant>,
    /// The completion summary, for example "Copied 120 items".
    pub(crate) message: String,
    counts: Option<ReportCounts>,
    pub(crate) details: Option<OperationDetails>,
    /// The history entry this job recorded, which its Undo applies to.
    pub(crate) history_id: Option<HistoryId>,
    /// The user has seen this failure in the Operations list.
    acknowledged: bool,
    /// The work of a queued job, taken when it starts.
    work: Option<Work>,
    /// What a job in [`JobState::NeedsAnswer`] asks.
    pub(crate) prompt: Option<ConflictPrompt>,
}

impl Job {
    pub(crate) fn cancelling(&self) -> bool {
        !matches!(self.state, JobState::Finished(_)) && self.progress.cancel_requested()
    }

    fn active(&self) -> bool {
        !matches!(self.state, JobState::Finished(_))
    }

    /// When the work began: its start, or its submission while it waits.
    pub(crate) fn began(&self) -> Instant {
        self.started_at.unwrap_or(self.queued_at)
    }

    /// Time the work ran, not counting time spent waiting in the queue.
    pub(crate) fn ran_for(&self, now: Instant) -> Duration {
        self.finished_at
            .unwrap_or(now)
            .saturating_duration_since(self.began())
    }

    /// Whether the run took long enough to leave its card for the pill.
    pub(crate) fn reached_pill(&self, now: Instant) -> bool {
        self.ran_for(now) >= CARD_COLLAPSE
    }

    /// Estimated time left, once there is enough progress to extrapolate.
    pub(crate) fn remaining(&self, now: Instant) -> Option<Duration> {
        let fraction = self.progress.fraction()?;
        let elapsed = now.saturating_duration_since(self.started_at?);
        if fraction < 0.03 || fraction >= 1.0 || elapsed < Duration::from_secs(1) {
            return None;
        }
        Some(elapsed.mul_f32((1.0 - fraction) / fraction))
    }

    /// The results dialog's heading and tallies, when the job kept counts.
    pub(crate) fn result_summary(&self) -> Option<ResultSummary> {
        let counts = self.counts.as_ref()?;
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        // Item tallies count inside folders: a folder kept by one locked
        // file still deleted everything else in it.
        let (done, failed) = counts
            .items
            .map_or((counts.completed, counts.failed), |items| {
                (
                    items.done as usize,
                    (items.failed as usize).max(counts.failed),
                )
            });
        let title = if failed > 0 {
            format!(
                "{} item{} couldn't be {}",
                crate::fs::format_count(failed as u64),
                plural(failed),
                lowercase_first(&counts.verb)
            )
        } else if counts.not_done > 0 {
            format!(
                "Stopped after {} of {} item{}",
                counts.completed,
                counts.total(),
                plural(counts.total())
            )
        } else {
            self.headline()
        };
        Some(ResultSummary {
            title,
            done,
            failed,
            not_done: counts.not_done,
            skipped: counts.skipped,
        })
    }

    /// A one-line result. Counts come from the report; the message text is
    /// only a fallback, since it can carry a long first-failure path.
    pub(crate) fn headline(&self) -> String {
        match (self.state, &self.counts) {
            (JobState::Finished(Outcome::Failed), Some(counts)) => {
                let (done, failed) = counts
                    .items
                    .map_or((counts.completed as u64, counts.failed as u64), |items| {
                        (items.done, items.failed.max(counts.failed as u64))
                    });
                format!(
                    "{}: {} done, {} failed",
                    counts.verb,
                    crate::fs::format_count(done),
                    crate::fs::format_count(failed)
                )
            }
            (JobState::Finished(Outcome::Cancelled), Some(counts)) => format!(
                "Canceled: {} of {} {}",
                counts.completed,
                counts.total(),
                lowercase_first(&counts.verb)
            ),
            (JobState::Finished(Outcome::Cancelled), None) if self.message.is_empty() => {
                "Canceled".to_string()
            }
            (JobState::Finished(Outcome::Cancelled), None)
                if !self.message.starts_with("Canceled") =>
            {
                format!("Canceled. {}", self.message)
            }
            (JobState::Finished(_), _) => self.message.clone(),
            _ => self.spec.title.clone(),
        }
    }
}

/// A finished job as its results dialog sums it up.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResultSummary {
    pub(crate) title: String,
    pub(crate) done: usize,
    pub(crate) failed: usize,
    pub(crate) not_done: usize,
    pub(crate) skipped: usize,
}

/// What the floating pill shows, most urgent first.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PillState {
    Hidden,
    Running {
        /// The single job's title, or `None` when several run or wait.
        title: Option<String>,
        active: usize,
        fraction: Option<f32>,
        cancelling: bool,
    },
    /// Jobs waiting for the user to answer a question.
    Waiting(usize),
    Problems(usize),
    Done(String),
    /// A recent cancel, with what was left undone.
    Cancelled(String),
}

#[derive(Default)]
pub(crate) struct Operations {
    pub(crate) jobs: Vec<Job>,
    next_id: u64,
    /// The newest finished job the UI has not yet announced (taskbar flash).
    unannounced: Option<u64>,
    /// What the UI last drew, to skip redraws when nothing visible changed.
    last_view: u64,
}

impl Operations {
    /// Add a job. It starts now when nothing else runs; otherwise it waits.
    /// `busy` covers work outside the job list, such as a rename. Returns the
    /// job id and, when it should start immediately, its work, or `None` when
    /// the same work is already waiting or running.
    pub(crate) fn submit(
        &mut self,
        spec: JobSpec,
        owner: usize,
        work: Work,
        busy: bool,
        now: Instant,
    ) -> Result<(u64, Option<Work>), Refusal> {
        let active = || self.jobs.iter().filter(|job| job.active());
        if spec.key.is_some() && active().any(|job| job.spec.key == spec.key) {
            return Err(Refusal::Repeat);
        }
        let overlaps = |job: &Job| {
            (job.spec.takes_sources || spec.takes_sources)
                && job.spec.sources.iter().any(|taken| {
                    spec.sources
                        .iter()
                        .any(|source| crate::cloud_sync::path_equal(taken, source))
                })
        };
        if active().any(overlaps) {
            return Err(Refusal::SourcesInUse);
        }
        self.next_id += 1;
        let id = self.next_id;
        // A job waiting for an answer does not hold up new work.
        let wait = busy
            || self
                .jobs
                .iter()
                .any(|job| matches!(job.state, JobState::Running | JobState::Queued));
        let (state, work, start_now) = if wait {
            (JobState::Queued, Some(work), None)
        } else {
            (JobState::Running, None, Some(work))
        };
        self.jobs.push(Job {
            id,
            spec,
            state,
            progress: ProgressHandle::new(owner),
            queued_at: now,
            started_at: (!wait).then_some(now),
            finished_at: None,
            message: String::new(),
            counts: None,
            details: None,
            history_id: None,
            acknowledged: false,
            work,
            prompt: None,
        });
        self.trim_history();
        Ok((id, start_now))
    }

    /// Hand out a finished job's retry once, so repeated clicks cannot queue
    /// the same remaining work twice.
    pub(crate) fn take_retry(
        &mut self,
        id: u64,
    ) -> Option<crate::operation_recovery::TransferRetry> {
        let job = self.job_mut(id)?;
        if job.active() {
            return None;
        }
        job.details.as_mut()?.retry.take()
    }

    /// Whether the job produced a report, so a success can read "✓ Copied 3 items".
    pub(crate) fn has_report(job: &Job) -> bool {
        job.counts.is_some()
    }

    pub(crate) fn queued_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|job| job.state == JobState::Queued)
            .count()
    }

    pub(crate) fn running(&self) -> Option<&Job> {
        self.jobs.iter().find(|job| job.state == JobState::Running)
    }

    pub(crate) fn job(&self, id: u64) -> Option<&Job> {
        self.jobs.iter().find(|job| job.id == id)
    }

    fn job_mut(&mut self, id: u64) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    /// Record the running job's result from its completion.
    /// Returns the finished job's id, or `None` when the completion belongs to
    /// work outside the job list.
    pub(crate) fn finish_running(
        &mut self,
        completion: &Completion,
        history_id: Option<HistoryId>,
        now: Instant,
    ) -> Option<u64> {
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.state == JobState::Running)?;
        job.state = JobState::Finished(outcome(completion, job.progress.cancel_requested()));
        // The worker's own finish time: the UI hears up to one poll later.
        job.finished_at = Some(job.progress.finished_at().unwrap_or(now));
        job.message = completion.message.clone();
        job.counts = completion.counts.clone();
        job.details = completion.details.clone();
        job.history_id = history_id;
        self.unannounced = Some(job.id);
        Some(job.id)
    }

    /// The running job stopped to ask about name clashes. It keeps its card
    /// and its claim on its sources, and the next queued job may start.
    pub(crate) fn ask_running(&mut self, question: ConflictQuestion) -> Option<u64> {
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.state == JobState::Running)?;
        job.state = JobState::NeedsAnswer;
        job.message = String::new();
        job.prompt = Some(ConflictPrompt {
            current: 0,
            apply_to_all: true,
            answers: ConflictResolution::new(),
            question,
        });
        Some(job.id)
    }

    /// Tick or clear "Do this for all".
    pub(crate) fn set_apply_to_all(&mut self, id: u64, apply_to_all: bool) {
        if let Some(prompt) = self.job_mut(id).and_then(|job| job.prompt.as_mut()) {
            prompt.apply_to_all = apply_to_all;
        }
    }

    /// Answer the clash being asked about, or every remaining clash when
    /// "Do this for all" is ticked. Once every clash has an answer the job
    /// waits in the queue again with those answers. Returns true then.
    pub(crate) fn answer(&mut self, id: u64, choice: ConflictChoice, now: Instant) -> bool {
        let Some(job) = self
            .job_mut(id)
            .filter(|job| job.state == JobState::NeedsAnswer)
        else {
            return false;
        };
        let Some(prompt) = job.prompt.as_mut() else {
            return false;
        };
        let upto = if prompt.apply_to_all {
            prompt.question.clashes.len()
        } else {
            prompt.current + 1
        };
        for clash in &prompt.question.clashes[prompt.current..upto] {
            prompt.answers.insert(clash.source.clone(), choice);
        }
        prompt.current = upto;
        if prompt.remaining() > 0 {
            return false;
        }
        let Some(prompt) = job.prompt.take() else {
            return false;
        };
        job.work = Some(Box::new(prompt.question.resume(prompt.answers)));
        job.state = JobState::Queued;
        // A fresh handle: the first run already marked the old one finished.
        job.progress = ProgressHandle::new(job.progress.owner());
        // Backdated past the card delay so the card stays up without a flicker.
        job.queued_at = now.checked_sub(CARD_DELAY).unwrap_or(now);
        job.started_at = None;
        true
    }

    pub(crate) fn take_unannounced_finish(&mut self) -> Option<u64> {
        self.unannounced.take()
    }

    /// Start the oldest waiting job, if nothing runs.
    pub(crate) fn start_next(&mut self, now: Instant) -> Option<(u64, Work)> {
        if self.running().is_some() {
            return None;
        }
        let job = self
            .jobs
            .iter_mut()
            .find(|job| job.state == JobState::Queued)?;
        job.state = JobState::Running;
        job.started_at = Some(now);
        Some((job.id, job.work.take()?))
    }

    /// Ask a job to stop. A waiting job is dropped at once; a running job
    /// stops at the worker's next safe point. Returns false when nothing changed.
    pub(crate) fn cancel(&mut self, id: u64, now: Instant) -> bool {
        let Some(job) = self.job_mut(id) else {
            return false;
        };
        match job.state {
            JobState::Queued => {
                job.progress.request_cancel();
                job.state = JobState::Finished(Outcome::Cancelled);
                job.finished_at = Some(now);
                job.message = "Canceled before it started".into();
                job.work = None;
                true
            }
            JobState::NeedsAnswer => {
                job.state = JobState::Finished(Outcome::Cancelled);
                job.finished_at = Some(now);
                job.message = "Canceled before anything moved".into();
                job.prompt = None;
                true
            }
            JobState::Running if job.progress.cancellable() => {
                job.progress.request_cancel();
                true
            }
            _ => false,
        }
    }

    /// Remove finished jobs from the list.
    pub(crate) fn clear_finished(&mut self) {
        self.jobs.retain(Job::active);
    }

    /// Opening the list counts as seeing every failure in it. Jobs still
    /// running are not seen yet: a later failure must still show.
    pub(crate) fn acknowledge_all(&mut self) {
        for job in self.jobs.iter_mut().filter(|job| !job.active()) {
            job.acknowledged = true;
        }
    }

    /// Opening one job's results counts as seeing it.
    pub(crate) fn acknowledge(&mut self, id: u64) {
        if let Some(job) = self.job_mut(id).filter(|job| !job.active()) {
            job.acknowledged = true;
        }
    }

    /// A job whose panel has closed shows its progress in the pill instead.
    pub(crate) fn forget_closed_panels(&mut self, open: impl Fn(PanelId) -> bool) {
        for job in &mut self.jobs {
            if job.spec.panel.is_some_and(|panel| !open(panel)) {
                job.spec.panel = None;
            }
        }
    }

    fn trim_history(&mut self) {
        let finished = self.jobs.iter().filter(|job| !job.active()).count();
        let mut excess = finished.saturating_sub(HISTORY_LIMIT);
        self.jobs.retain(|job| {
            if excess > 0 && !job.active() {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }

    /// Jobs whose card should be on screen in `panel`.
    #[cfg(test)]
    pub(crate) fn card_jobs(&self, panel: PanelId, now: Instant) -> Vec<&Job> {
        self.jobs
            .iter()
            .filter(|job| job.spec.panel == Some(panel) && card_visible(job, now))
            .collect()
    }

    pub(crate) fn pill(&self, now: Instant) -> PillState {
        let waiting = self
            .jobs
            .iter()
            .filter(|job| job.state == JobState::NeedsAnswer)
            .count();
        if waiting > 0 {
            return PillState::Waiting(waiting);
        }
        let mut active = 0;
        let mut single = None;
        let mut fraction_sum = 0.0;
        let mut any_fraction = false;
        let mut show = false;
        let mut cancelling = true;
        // Jobs finished since the oldest active one was queued count as done,
        // so overall progress does not drop when the next job starts.
        let batch_start = self
            .jobs
            .iter()
            .filter(|job| job.active())
            .map(|job| job.queued_at)
            .min();
        let finished_in_batch = batch_start.map_or(0, |start| {
            self.jobs
                .iter()
                .filter(|job| {
                    job.started_at.is_some() && job.finished_at.is_some_and(|at| at >= start)
                })
                .count()
        });
        for job in self.jobs.iter().filter(|job| job.active()) {
            active += 1;
            single = Some(job);
            cancelling &= job.cancelling();
            if job.state == JobState::Running {
                if let Some(fraction) = job.progress.fraction() {
                    fraction_sum += fraction;
                    any_fraction = true;
                }
            }
            let age = now.saturating_duration_since(job.began());
            // Past its card, or work with no card (no panel), shows in the pill.
            show |= age >= CARD_COLLAPSE || (job.spec.panel.is_none() && age >= CARD_DELAY);
        }
        if active > 0 && (show || active > 1) {
            return PillState::Running {
                title: (active == 1)
                    .then(|| single.map(|job| job.spec.title.clone()))
                    .flatten(),
                active,
                fraction: any_fraction.then(|| {
                    (fraction_sum + finished_in_batch as f32) / (active + finished_in_batch) as f32
                }),
                cancelling,
            };
        }
        let problems = self
            .jobs
            .iter()
            .filter(|job| job.state == JobState::Finished(Outcome::Failed) && !job.acknowledged)
            .count();
        if problems > 0 {
            return PillState::Problems(problems);
        }
        let recent = |job: &&Job| {
            job.finished_at
                .is_some_and(|at| now.saturating_duration_since(at) < DONE_FLASH)
        };
        match self.jobs.iter().rev().filter(recent).find(|job| {
            job.state == JobState::Finished(Outcome::Cancelled)
                || (job.state == JobState::Finished(Outcome::Succeeded)
                    && job.counts.is_some()
                    && job.reached_pill(now))
        }) {
            Some(job) if job.state == JobState::Finished(Outcome::Cancelled) => {
                PillState::Cancelled(job.headline())
            }
            Some(job) => PillState::Done(job.message.clone()),
            None => PillState::Hidden,
        }
    }

    /// Whether anything the UI shows for jobs changed since the last call:
    /// card visibility, whole-percent progress, time left, state, or the
    /// pill. Lets the backend poll skip redraws while nothing visible moves.
    pub(crate) fn take_visible_change(&mut self, now: Instant, list_open: bool) -> bool {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        list_open.hash(&mut hasher);
        for job in &self.jobs {
            job.id.hash(&mut hasher);
            job.state.hash(&mut hasher);
            // Visible starts the fade-out; on screen ends it.
            card_visible(job, now).hash(&mut hasher);
            card_on_screen(job, now).hash(&mut hasher);
            job.progress.cancellable().hash(&mut hasher);
            job.cancelling().hash(&mut hasher);
            if job.state == JobState::Running {
                job.progress
                    .fraction()
                    .map(|fraction| (fraction * 100.0) as u32)
                    .hash(&mut hasher);
                progress_stats(job, now).hash(&mut hasher);
            }
        }
        std::mem::discriminant(&self.pill(now)).hash(&mut hasher);
        let view = hasher.finish();
        let changed = view != self.last_view;
        self.last_view = view;
        changed
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TaskbarState {
    None,
    Progress(Option<f32>),
    /// Yellow: a job waits for the user.
    Paused,
    Error,
}

/// The taskbar mirrors the pill; errors show once nothing runs.
pub(crate) fn taskbar_state(pill: &PillState, running: bool) -> TaskbarState {
    match pill {
        PillState::Running { fraction, .. } => TaskbarState::Progress(*fraction),
        PillState::Waiting(_) => TaskbarState::Paused,
        PillState::Problems(_) => TaskbarState::Error,
        _ if running => TaskbarState::Progress(None),
        _ => TaskbarState::None,
    }
}

/// A job shows its card after [`CARD_DELAY`] until it either shrinks into the
/// pill at [`CARD_COLLAPSE`] or finishes. A job that finished while its card
/// was up keeps the card briefly to show the result; a cancel summary stays
/// longer because it offers Retry remaining.
pub(crate) fn card_visible(job: &Job, now: Instant) -> bool {
    // A question stays in its card until it is answered.
    if job.state == JobState::NeedsAnswer {
        return true;
    }
    // A worker that already finished counts as finished, so work done in a
    // few milliseconds never shows a card while its result is in transit.
    let finished = job.finished_at.or_else(|| job.progress.finished_at());
    let Some(finished) = finished else {
        return (CARD_DELAY..CARD_COLLAPSE).contains(&now.saturating_duration_since(job.began()));
    };
    let ran = finished.saturating_duration_since(job.began());
    let linger = if job.state == JobState::Finished(Outcome::Cancelled) {
        DONE_FLASH
    } else {
        CARD_LINGER
    };
    (CARD_DELAY..CARD_COLLAPSE).contains(&ran) && now.saturating_duration_since(finished) < linger
}

/// How a completion reads. Cancels and skips, whether asked for in Drift
/// or in the Shell's own window, are not failures; a cancel that arrived
/// after the last item finished leaves a successful run.
fn outcome(completion: &Completion, cancel_requested: bool) -> Outcome {
    if completion.details.is_none() {
        return Outcome::Succeeded;
    }
    match &completion.counts {
        // Real failures stay failures, even when a cancel came too.
        Some(counts) if counts.failed > 0 => Outcome::Failed,
        Some(counts) if cancel_requested || counts.not_done > 0 => Outcome::Cancelled,
        // Items skipped on purpose leave a successful run.
        Some(counts) if counts.skipped > 0 => Outcome::Succeeded,
        // An error without a report (a panic, a refusal) is a failure even
        // when a cancel was asked for.
        _ => Outcome::Failed,
    }
}

/// "Moved to Recycle Bin" -> "moved to Recycle Bin".
fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Visible now, or hidden recently enough that its fade-out is still drawing.
pub(crate) fn card_on_screen(job: &Job, now: Instant) -> bool {
    card_visible(job, now)
        || now
            .checked_sub(CARD_FADE)
            .is_some_and(|before| card_visible(job, before))
}

/// "3 items" or the single item's name.
/// The line under a running job's bar: "29% · 157.2K of 542.8K items · 1
/// min left", or "Counting items · 12.3K found" before the work knows its
/// size. `None` while there is nothing to say.
pub(crate) fn progress_stats(job: &Job, now: Instant) -> Option<String> {
    use crate::fs::format_count;
    let mut parts = Vec::new();
    match job.progress.items() {
        Some(ItemCount::Counting(found)) => {
            return Some(format!("Counting items · {} found", format_count(found)));
        }
        Some(ItemCount::Progress { done, total }) => {
            if let Some(fraction) = job.progress.fraction() {
                parts.push(format!("{}%", (fraction * 100.0) as u32));
            }
            parts.push(format!(
                "{} of {} items",
                format_count(done),
                format_count(total)
            ));
        }
        Some(ItemCount::Open(done)) => {
            return Some(format!("{} items done", format_count(done)));
        }
        None => parts.push(format!("{}%", (job.progress.fraction()? * 100.0) as u32)),
    }
    if let Some(left) = job.remaining(now) {
        parts.push(format_remaining(left));
    }
    Some(parts.join(" · "))
}

pub(crate) fn describe_items(paths: &[std::path::PathBuf], noun: &str) -> String {
    match paths {
        [single] => single
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| single.display().to_string()),
        _ => format!("{} {noun}s", paths.len()),
    }
}

/// "12 s" / "3 min".
pub(crate) fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs < 90 {
        format!("{secs} s")
    } else {
        format!("{} min", secs.div_ceil(60))
    }
}

/// "about 12 s left".
pub(crate) fn format_remaining(remaining: Duration) -> String {
    format!(
        "about {} left",
        format_duration(remaining.max(Duration::from_secs(1)))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work() -> Work {
        Box::new(|| Completion::message("done"))
    }

    fn submit(ops: &mut Operations, now: Instant) -> (u64, Option<Work>) {
        let busy = false;
        ops.submit(
            JobSpec {
                title: "Copying 3 items".into(),
                detail: "to Backup".into(),
                panel: Some(PanelId::from(0)),
                key: None,
                sources: Vec::new(),
                takes_sources: false,
            },
            0,
            work(),
            busy,
            now,
        )
        .unwrap()
    }

    fn completion(message: &str, counts: Option<ReportCounts>, failed: bool) -> Completion {
        let mut completion = Completion::message(message);
        completion.counts = counts;
        completion.details = failed.then(|| OperationDetails {
            summary: message.into(),
            lines: Vec::new(),
            retry: None,
        });
        completion
    }

    fn counts(verb: &str, completed: usize, failed: usize, not_done: usize) -> ReportCounts {
        ReportCounts {
            verb: verb.into(),
            completed,
            failed,
            not_done,
            skipped: 0,
            items: None,
        }
    }

    #[test]
    fn item_counts_show_under_the_bar_while_counting_and_working() {
        let start = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, start);
        let job = ops.job(id).unwrap();
        assert_eq!(progress_stats(job, start), None, "nothing reported yet");

        job.progress.report_found(12_345);
        assert_eq!(
            progress_stats(job, start).as_deref(),
            Some("Counting items · 12.3K found")
        );

        job.progress.begin_batch();
        job.progress.report_items(250, 1_000);
        assert_eq!(
            progress_stats(job, start).as_deref(),
            Some("25% · 250 of 1.0K items")
        );

        job.progress.report_items_open(1_200);
        assert_eq!(
            progress_stats(job, start).as_deref(),
            Some("1.2K items done")
        );
        assert_eq!(job.progress.fraction(), None, "the bar turns indeterminate");
    }

    fn question(names: &[&str]) -> ConflictQuestion {
        ConflictQuestion::for_test(
            names
                .iter()
                .map(|name| crate::fs::NameClash {
                    source: std::path::PathBuf::from(format!(r"C:\src\{name}")),
                    existing_is_folder: false,
                })
                .collect(),
            std::path::PathBuf::from(r"C:\Backup"),
        )
    }

    #[test]
    fn a_move_that_asks_waits_in_its_card_while_other_jobs_run() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (asking, _) = submit(&mut ops, t0);
        let (queued, run) = submit(&mut ops, t0);
        assert!(run.is_none());
        assert_eq!(ops.ask_running(question(&["a.txt", "b.txt"])), Some(asking));
        assert_eq!(ops.job(asking).unwrap().state, JobState::NeedsAnswer);
        // The queue moves on without the answer.
        assert_eq!(ops.start_next(t0).map(|(id, _)| id), Some(queued));
        let later = t0 + Duration::from_secs(30);
        let cards: Vec<u64> = ops
            .card_jobs(PanelId::from(0), later)
            .iter()
            .map(|job| job.id)
            .collect();
        assert_eq!(cards, vec![asking], "the question keeps its card");
        assert_eq!(ops.pill(later), PillState::Waiting(1));
        assert_eq!(taskbar_state(&ops.pill(later), true), TaskbarState::Paused);
        ops.finish_running(&completion("Copied 3 items", None, false), None, later);
        // New work starts at once: nothing runs, and the question does not block it.
        let (_, run) = submit(&mut ops, later);
        assert!(run.is_some());
    }

    #[test]
    fn answering_one_at_a_time_requeues_the_move_once_every_clash_is_answered() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        ops.ask_running(question(&["a.txt", "b.txt", "c.txt"]));
        ops.set_apply_to_all(id, false);
        assert!(!ops.answer(id, ConflictChoice::Skip, t0));
        assert_eq!(ops.job(id).unwrap().prompt.as_ref().unwrap().remaining(), 2);
        // Ticking "Do this for all" again answers the rest at once.
        ops.set_apply_to_all(id, true);
        assert!(ops.answer(id, ConflictChoice::KeepBoth, t0));
        let job = ops.job(id).unwrap();
        assert_eq!(job.state, JobState::Queued);
        assert!(job.prompt.is_none());
        assert!(
            card_visible(job, t0),
            "no gap between the question and the run"
        );
        assert_eq!(ops.start_next(t0).map(|(started, _)| started), Some(id));
        assert!(!ops.job(id).unwrap().progress.cancel_requested());
    }

    #[test]
    fn cancelling_a_question_releases_its_sources() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let spec = || JobSpec {
            title: "Moving a.txt".into(),
            detail: "to Backup".into(),
            panel: Some(PanelId::from(0)),
            key: Some(7),
            sources: vec![std::path::PathBuf::from(r"C:\src\a.txt")],
            takes_sources: true,
        };
        let (id, _) = ops.submit(spec(), 0, work(), false, t0).unwrap();
        ops.ask_running(question(&["a.txt"]));
        assert!(
            ops.submit(spec(), 0, work(), false, t0).is_err(),
            "a waiting move still holds its sources"
        );
        assert!(ops.cancel(id, t0));
        assert_eq!(
            ops.job(id).unwrap().state,
            JobState::Finished(Outcome::Cancelled)
        );
        assert!(ops.submit(spec(), 0, work(), false, t0).is_ok());
    }

    #[test]
    fn second_job_waits_and_starts_after_the_first_finishes() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (first, run) = submit(&mut ops, t0);
        assert!(run.is_some());
        let (second, run) = submit(&mut ops, t0);
        assert!(run.is_none(), "a second job must queue, not run alongside");
        assert_eq!(ops.job(second).unwrap().state, JobState::Queued);
        assert_eq!(ops.queued_count(), 1);
        assert!(
            ops.start_next(t0).is_none(),
            "nothing starts while one runs"
        );

        ops.finish_running(&completion("Copied 3 items", None, false), None, t0);
        assert_eq!(
            ops.job(first).unwrap().state,
            JobState::Finished(Outcome::Succeeded)
        );
        let (started, _) = ops.start_next(t0).unwrap();
        assert_eq!(started, second);
        assert_eq!(ops.job(second).unwrap().state, JobState::Running);
        assert_eq!(ops.queued_count(), 0);
    }

    #[test]
    fn cancelling_a_waiting_job_removes_it_from_the_queue() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        submit(&mut ops, t0);
        let (second, _) = submit(&mut ops, t0);
        assert!(ops.cancel(second, t0));
        assert_eq!(
            ops.job(second).unwrap().state,
            JobState::Finished(Outcome::Cancelled)
        );
        ops.finish_running(&completion("done", None, false), None, t0);
        assert!(ops.start_next(t0).is_none());
    }

    #[test]
    fn running_jobs_cancel_only_when_the_worker_supports_it() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        assert!(!ops.cancel(id, t0), "no cancel before the worker opts in");
        ops.job(id).unwrap().progress.mark_cancellable();
        assert!(ops.cancel(id, t0));
        assert!(ops.job(id).unwrap().cancelling());
        // A cancelled run reads as cancelled even though its report has details.
        let done = completion(
            "Copied: 34 completed, 86 canceled",
            Some(counts("Copied", 34, 0, 86)),
            true,
        );
        ops.finish_running(&done, None, t0);
        let job = ops.job(id).unwrap();
        assert_eq!(job.state, JobState::Finished(Outcome::Cancelled));
        assert_eq!(job.headline(), "Canceled: 34 of 120 copied");
    }

    #[test]
    fn a_cancel_that_arrives_after_the_work_finished_reads_as_success() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        ops.job(id).unwrap().progress.mark_cancellable();
        assert!(ops.cancel(id, t0));
        ops.finish_running(&completion("Copied 3 items", None, false), None, t0);
        assert_eq!(
            ops.job(id).unwrap().state,
            JobState::Finished(Outcome::Succeeded)
        );
    }

    #[test]
    fn card_shows_after_a_delay_then_hands_over_to_the_pill() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        assert!(
            ops.card_jobs(PanelId::from(0), at(50)).is_empty(),
            "fast work shows nothing"
        );
        assert_eq!(ops.pill(at(50)), PillState::Hidden);
        assert_eq!(ops.card_jobs(PanelId::from(0), at(500)).len(), 1);
        assert_eq!(ops.pill(at(500)), PillState::Hidden);
        assert!(ops.card_jobs(PanelId::from(0), at(2100)).is_empty());
        ops.job(id).unwrap().progress.report(25, 100);
        assert_eq!(
            ops.pill(at(2100)),
            PillState::Running {
                title: Some("Copying 3 items".into()),
                active: 1,
                fraction: Some(0.25),
                cancelling: false
            }
        );
        let copied = completion("Copied 3 items", Some(counts("Copied", 3, 0, 0)), false);
        ops.finish_running(&copied, None, at(3000));
        assert_eq!(ops.pill(at(4000)), PillState::Done("Copied 3 items".into()));
        assert_eq!(ops.pill(at(8000)), PillState::Hidden);
    }

    #[test]
    fn a_quick_finish_keeps_the_card_briefly_and_skips_the_pill() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        submit(&mut ops, t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        ops.finish_running(&completion("Copied 3 items", None, false), None, at(600));
        assert_eq!(ops.card_jobs(PanelId::from(0), at(1000)).len(), 1);
        assert!(ops.card_jobs(PanelId::from(0), at(2000)).is_empty());
        assert_eq!(ops.pill(at(1000)), PillState::Hidden);
    }

    #[test]
    fn the_results_heading_names_what_failed_or_stopped() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (failed, _) = submit(&mut ops, t0);
        ops.finish_running(
            &completion("x", Some(counts("Permanently deleted", 0, 1, 0)), true),
            None,
            t0,
        );
        let summary = ops.job(failed).unwrap().result_summary().unwrap();
        assert_eq!(summary.title, "1 item couldn't be permanently deleted");
        assert_eq!((summary.done, summary.failed), (0, 1));
        let (stopped, _) = submit(&mut ops, t0);
        ops.finish_running(
            &completion("x", Some(counts("Copied", 3, 0, 7)), true),
            None,
            t0,
        );
        let summary = ops.job(stopped).unwrap().result_summary().unwrap();
        assert_eq!(summary.title, "Stopped after 3 of 10 items");
        assert_eq!(summary.not_done, 7);
        // A folder kept by two locked files still deleted the rest of it.
        let (folder, _) = submit(&mut ops, t0);
        let tallied = ReportCounts {
            items: Some(crate::fs::ItemTally {
                done: 40_000,
                failed: 2,
            }),
            ..counts("Permanently deleted", 0, 1, 0)
        };
        ops.finish_running(&completion("x", Some(tallied), true), None, t0);
        let job = ops.job(folder).unwrap();
        let summary = job.result_summary().unwrap();
        assert_eq!(summary.title, "2 items couldn't be permanently deleted");
        assert_eq!((summary.done, summary.failed), (40_000, 2));
        assert_eq!(job.headline(), "Permanently deleted: 40.0K done, 2 failed");
    }

    #[test]
    fn failures_stay_in_the_pill_until_seen() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        let failed = completion(
            r"Duplicated: 3 succeeded, 1 failed (C:\a (1)\missing.txt: not found)",
            Some(counts("Duplicated", 3, 1, 0)),
            true,
        );
        ops.finish_running(&failed, None, t0);
        assert_eq!(
            ops.job(id).unwrap().headline(),
            "Duplicated: 3 done, 1 failed",
            "the headline leaves the long path to the results report"
        );
        let later = t0 + Duration::from_secs(60);
        let pill = ops.pill(later);
        assert_eq!(pill, PillState::Problems(1));
        assert_eq!(taskbar_state(&pill, false), TaskbarState::Error);
        ops.acknowledge_all();
        assert_eq!(ops.pill(later), PillState::Hidden);
    }

    #[test]
    fn redraws_are_requested_only_when_something_visible_changes() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        assert!(ops.take_visible_change(at(0), false));
        assert!(!ops.take_visible_change(at(50), false), "nothing moved");
        assert!(ops.take_visible_change(at(200), false), "the card appeared");
        let progress = ops.job(id).unwrap().progress.clone();
        progress.report(101, 1000);
        assert!(ops.take_visible_change(at(250), false));
        progress.report(105, 1000);
        assert!(
            !ops.take_visible_change(at(300), false),
            "same whole percent"
        );
        ops.finish_running(&completion("Copied 3 items", None, false), None, at(400));
        assert!(ops.take_visible_change(at(450), false));
        assert!(
            ops.take_visible_change(at(1700), false),
            "the card lingered, then hid"
        );
        assert!(
            ops.take_visible_change(at(2200), false),
            "its fade finished"
        );
        assert!(!ops.take_visible_change(at(9000), false), "idle");
    }

    #[test]
    fn a_quick_job_shows_no_card_even_before_the_ui_hears_it_finished() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        // The worker finished at 20 ms; the poll delivers it at 160 ms.
        ops.job(id).unwrap().progress.mark_finished(at(20));
        assert!(ops.card_jobs(PanelId::from(0), at(155)).is_empty());
        ops.finish_running(&completion("Copied 1 item", None, false), None, at(160));
        assert_eq!(ops.job(id).unwrap().finished_at, Some(at(20)));
        assert!(ops.card_jobs(PanelId::from(0), at(200)).is_empty());
    }

    #[test]
    fn skipped_items_read_as_skipped_not_as_cancels_or_failures() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        let skipped = completion(
            "Moved 2, skipped 1",
            Some(ReportCounts {
                skipped: 1,
                ..counts("Moved", 2, 0, 0)
            }),
            true,
        );
        ops.finish_running(&skipped, None, t0);
        let job = ops.job(id).unwrap();
        assert_eq!(job.state, JobState::Finished(Outcome::Succeeded));
        assert_eq!(job.headline(), "Moved 2, skipped 1");
        assert_ne!(ops.pill(t0), PillState::Problems(1));
    }

    #[test]
    fn plain_messages_do_not_flash_as_successes() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        submit(&mut ops, t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        let note = completion("The drop would not change any paths", None, false);
        ops.finish_running(&note, None, at(3000));
        assert_eq!(ops.pill(at(3500)), PillState::Hidden);
    }

    #[test]
    fn overall_progress_does_not_drop_when_the_next_job_starts() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (first, _) = submit(&mut ops, t0);
        submit(&mut ops, t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        ops.job(first).unwrap().progress.report(98, 100);
        let fraction = |pill| match pill {
            PillState::Running { fraction, .. } => fraction.unwrap(),
            other => panic!("{other:?}"),
        };
        let before = fraction(ops.pill(at(2500)));
        ops.finish_running(&completion("Copied 3 items", None, false), None, at(2600));
        let (second, _) = ops.start_next(at(2600)).unwrap();
        ops.job(second).unwrap().progress.report(0, 100);
        // Past the second job's card, the pill shows both jobs' share.
        let after = fraction(ops.pill(at(4700)));
        assert!(after >= before, "{after} < {before}");
    }

    #[test]
    fn a_repeat_of_waiting_or_running_work_is_dropped() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let spec = |destination: &str| JobSpec {
            title: "Moving a.txt".into(),
            detail: format!("to {destination}"),
            panel: Some(PanelId::from(0)),
            key: Some(job_key(("move", "a.txt", destination))),
            sources: vec!["C:\\work\\a.txt".into()],
            takes_sources: true,
        };
        assert!(ops.submit(spec("X"), 0, work(), false, t0).is_ok());
        assert_eq!(
            ops.submit(spec("X"), 0, work(), false, t0).err(),
            Some(Refusal::Repeat)
        );
        assert_eq!(
            ops.submit(spec("Y"), 0, work(), false, t0).err(),
            Some(Refusal::SourcesInUse),
            "a file being moved cannot be moved somewhere else too"
        );
        ops.finish_running(&completion("Moved a.txt", None, false), None, t0);
        assert!(
            ops.submit(spec("Y"), 0, work(), false, t0).is_ok(),
            "allowed again once the first finished"
        );
    }

    #[test]
    fn a_retry_is_handed_out_once() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        let mut failed = completion(
            "Copied: 8 done, 2 failed",
            Some(counts("Copied", 8, 2, 0)),
            true,
        );
        failed.details.as_mut().unwrap().retry = Some(crate::operation_recovery::TransferRetry {
            paths: vec!["a.txt".into()],
            portable_sources: Vec::new(),
            destination: crate::operation_recovery::TransferDestination::SourceParents,
            mode: crate::fs::TransferMode::Copy,
            conflict_resolution: None,
            pending_generation: None,
        });
        ops.finish_running(&failed, None, t0);
        assert!(ops.take_retry(id).is_some());
        assert!(ops.take_retry(id).is_none());
    }

    #[test]
    fn a_cancelled_queued_job_does_not_inflate_overall_progress() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (first, _) = submit(&mut ops, t0);
        let (second, _) = submit(&mut ops, t0);
        ops.job(first).unwrap().progress.report(10, 100);
        assert!(ops.cancel(second, t0));
        match ops.pill(t0 + Duration::from_secs(3)) {
            PillState::Running { fraction, .. } => assert_eq!(fraction, Some(0.1)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_job_that_waited_is_timed_from_its_start() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        submit(&mut ops, t0);
        let (second, _) = submit(&mut ops, t0);
        let at = |ms| t0 + Duration::from_millis(ms);
        ops.finish_running(&completion("Copied 3 items", None, false), None, at(8000));
        ops.start_next(at(8000));
        assert_eq!(
            ops.card_jobs(PanelId::from(0), at(8300)).len(),
            1,
            "its card shows once it runs"
        );
        let job = ops.job(second).unwrap();
        assert!(!job.reached_pill(at(8300)));
        assert_eq!(job.ran_for(at(8300)), Duration::from_millis(300));
    }

    #[test]
    fn failures_still_show_after_the_list_was_opened_during_the_run() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        submit(&mut ops, t0);
        ops.acknowledge_all();
        let failed = completion(
            "Copied: 1 done, 2 failed",
            Some(counts("Copied", 1, 2, 0)),
            true,
        );
        ops.finish_running(&failed, None, t0);
        assert_eq!(ops.pill(t0), PillState::Problems(1));
    }

    #[test]
    fn failures_win_over_a_cancel_and_verbs_keep_their_names() {
        let t0 = Instant::now();
        let mut ops = Operations::default();
        let (id, _) = submit(&mut ops, t0);
        ops.job(id).unwrap().progress.mark_cancellable();
        ops.cancel(id, t0);
        let mixed = completion(
            "Copied: 40 completed",
            Some(counts("Copied", 40, 3, 57)),
            true,
        );
        ops.finish_running(&mixed, None, t0);
        assert_eq!(
            ops.job(id).unwrap().state,
            JobState::Finished(Outcome::Failed)
        );

        let (id, _) = submit(&mut ops, t0);
        ops.job(id).unwrap().progress.mark_cancellable();
        ops.cancel(id, t0);
        let recycled = completion(
            "Moved to Recycle Bin: 2 completed, 3 canceled",
            Some(counts("Moved to Recycle Bin", 2, 0, 3)),
            true,
        );
        ops.finish_running(&recycled, None, t0);
        assert_eq!(
            ops.job(id).unwrap().headline(),
            "Canceled: 2 of 5 moved to Recycle Bin"
        );
    }

    #[test]
    fn unknown_batch_counts_stay_indeterminate_and_cancellable() {
        let handle = ProgressHandle::new(0);
        handle.expect_unknown_batches();
        handle.begin_batch();
        handle.report(50, 100);
        assert_eq!(handle.fraction(), None);
        assert!(!handle.in_last_batch());
        assert!(handle.cancellable());
    }

    #[test]
    fn progress_spans_every_announced_shell_batch() {
        let handle = ProgressHandle::new(0);
        handle.expect_batches(2);
        handle.begin_batch();
        handle.report(50, 100);
        assert_eq!(handle.fraction(), Some(0.25));
        handle.begin_batch();
        handle.report(50, 100);
        assert_eq!(handle.fraction(), Some(0.75));
        // An unannounced third batch makes the overall share unknown.
        handle.begin_batch();
        handle.report(50, 100);
        assert_eq!(handle.fraction(), None);
    }

    #[test]
    fn a_new_batch_reads_as_unknown_until_it_reports() {
        let handle = ProgressHandle::new(0);
        handle.expect_batches(2);
        handle.begin_batch();
        handle.report(100, 100);
        assert_eq!(handle.fraction(), Some(0.5));
        handle.begin_batch();
        assert_eq!(
            handle.fraction(),
            None,
            "never the old share with the new count"
        );
    }

    #[test]
    fn progress_is_visible_only_on_the_thread_running_the_job() {
        let handle = ProgressHandle::new(7);
        assert!(current().is_none());
        run_with(handle.clone(), || {
            current().unwrap().report(5, 10);
            std::thread::spawn(|| assert!(current().is_none()))
                .join()
                .unwrap();
        });
        assert!(current().is_none());
        assert_eq!(handle.fraction(), Some(0.5));
        assert_eq!(handle.owner(), 7);
    }
}
