//! Keyed, latest-wins background work.
//!
//! A `Worker` owns one or more threads that take requests from one shared
//! queue. Requests run in the order they were sent, unless the worker is
//! `coalescing`, in which case only the newest queued request runs and older
//! ones are settled as skipped. Each key keeps a generation number, and only
//! the newest generation for a key may deliver its result. A superseded or
//! cancelled request that is still queued is skipped without running, and one
//! already running finishes, but its result is dropped when it arrives. This
//! is the rule the per-worker `*_generation` fields enforced before this type
//! existed (architecture P2.0).
//!
//! Requests go to a foreground lane by default, and a request may go to a
//! background lane. Foreground requests run first. `promote` moves a queued
//! background request to the foreground lane.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;

/// How queued requests are run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Queueing {
    /// Every request runs, in order.
    Each,
    /// Only the newest queued request runs. Older queued requests are skipped.
    Latest,
}

/// Which lane a request waits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    Foreground,
    Background,
}

struct Job<K, Req> {
    key: K,
    generation: u64,
    req: Req,
}

/// What a thread reports back. `None` means the request was skipped.
type Settled<K, Resp> = (K, u64, Option<Resp>);

struct QueueState<K, Req> {
    foreground: VecDeque<Job<K, Req>>,
    background: VecDeque<Job<K, Req>>,
    /// A full foreground lane refuses new requests. `None` means no limit.
    capacity: Option<usize>,
    closed: bool,
}

/// The queue the threads share.
struct Shared<K, Req> {
    state: Mutex<QueueState<K, Req>>,
    ready: Condvar,
}

impl<K, Req> Shared<K, Req> {
    fn new(capacity: Option<usize>) -> Self {
        Self {
            state: Mutex::new(QueueState {
                foreground: VecDeque::new(),
                background: VecDeque::new(),
                capacity,
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, QueueState<K, Req>> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Queues `job`. Returns false when the queue is closed or its lane is full.
    fn push(&self, job: Job<K, Req>, lane: Lane) -> bool {
        let mut state = self.lock();
        if state.closed {
            return false;
        }
        match lane {
            Lane::Foreground => {
                if state
                    .capacity
                    .is_some_and(|capacity| state.foreground.len() >= capacity)
                {
                    return false;
                }
                state.foreground.push_back(job);
            }
            Lane::Background => state.background.push_back(job),
        }
        self.ready.notify_one();
        true
    }

    /// The next job to run: foreground first, then background. Blocks while
    /// both lanes are empty, and returns `None` once the queue is closed.
    fn take(&self) -> Option<Job<K, Req>> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if let Some(job) = state.foreground.pop_front() {
                return Some(job);
            }
            if let Some(job) = state.background.pop_front() {
                return Some(job);
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    /// The next foreground job, if one is already queued. Never blocks.
    fn try_take_foreground(&self) -> Option<Job<K, Req>> {
        self.lock().foreground.pop_front()
    }

    /// Moves the queued background job for `key` at `generation` to the
    /// foreground lane. Returns false when it is not queued there any more.
    fn promote(&self, key: &K, generation: u64) -> bool
    where
        K: PartialEq,
    {
        let mut state = self.lock();
        let Some(index) = state
            .background
            .iter()
            .position(|job| job.key == *key && job.generation == generation)
        else {
            return false;
        };
        let Some(job) = state.background.remove(index) else {
            return false;
        };
        state.foreground.push_back(job);
        self.ready.notify_one();
        true
    }

    /// Stops the queue. Queued jobs are dropped, and every thread returns from `take`.
    fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.foreground.clear();
        state.background.clear();
        self.ready.notify_all();
    }
}

/// The generation each key's result must carry to be accepted. Shared with the
/// threads, so a queued job whose request has been superseded is skipped.
type Current<K> = Arc<Mutex<HashMap<K, u64>>>;

fn is_current<K: Hash + Eq>(current: &Current<K>, key: &K, generation: u64) -> bool {
    current
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(key)
        == Some(&generation)
}

pub(crate) struct Worker<K, Req, Resp> {
    shared: Arc<Shared<K, Req>>,
    results: Receiver<Settled<K, Resp>>,
    current: Current<K>,
    /// Keys with a request in flight, and the generation they are waiting on.
    pending: HashMap<K, u64>,
    next_generation: u64,
    /// Set on drop. A batched run can check it to stop early.
    stop: Arc<AtomicBool>,
    /// Joined on drop unless `detach` was called.
    threads: Vec<thread::JoinHandle<()>>,
    join_on_drop: bool,
}

impl<K, Req, Resp> Drop for Worker<K, Req, Resp> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.shared.close();
        if self.join_on_drop {
            for thread in self.threads.drain(..) {
                let _ = thread.join();
            }
        }
    }
}

impl<K, Req, Resp> Worker<K, Req, Resp>
where
    K: Hash + Eq + Clone + Send + 'static,
    Req: Send + 'static,
    Resp: Send + 'static,
{
    /// Starts a worker whose every request runs. `name` labels the thread in
    /// debuggers and profilers.
    pub(crate) fn new(name: &str, run: impl Fn(Req) -> Resp + Send + Sync + 'static) -> Self {
        Self::spawn(name, 1, Queueing::Each, None, run)
    }

    /// Starts a worker with `threads` threads that share one queue, so up to
    /// that many requests run at once. Use it for reads that may block on a
    /// slow device, such as a network share.
    pub(crate) fn pooled(
        name: &str,
        threads: usize,
        run: impl Fn(Req) -> Resp + Send + Sync + 'static,
    ) -> Self {
        Self::spawn(name, threads.max(1), Queueing::Each, None, run)
    }

    /// Starts a worker that runs only the newest queued request. Use it when
    /// requests arrive faster than they finish, such as while the selection moves.
    pub(crate) fn coalescing(
        name: &str,
        run: impl Fn(Req) -> Resp + Send + Sync + 'static,
    ) -> Self {
        Self::spawn(name, 1, Queueing::Latest, None, run)
    }

    /// Starts a worker whose foreground lane holds at most `capacity` waiting
    /// requests. `request` returns false when the lane is full, and the key
    /// stays unrequested, so the caller can ask again later.
    pub(crate) fn bounded(
        name: &str,
        capacity: usize,
        run: impl Fn(Req) -> Resp + Send + Sync + 'static,
    ) -> Self {
        Self::spawn(name, 1, Queueing::Each, Some(capacity), run)
    }

    /// Starts a worker whose thread takes every foreground request queued at
    /// that moment as one batch. `run` gets the batch and returns one response
    /// per request, in the same order, so it can share work across the batch,
    /// such as one repository read for several panels. It also gets the stop
    /// flag, which is set when the worker is dropped. A batch that returns fewer
    /// responses than requests settles the rest as skipped.
    pub(crate) fn batched(
        name: &str,
        run: impl Fn(Vec<Req>, &Arc<AtomicBool>) -> Vec<Resp> + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::new(None));
        let current: Current<K> = Arc::new(Mutex::new(HashMap::new()));
        let (result_tx, results) = mpsc::channel::<Settled<K, Resp>>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let shared = Arc::clone(&shared);
            let current = Arc::clone(&current);
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name(name.into())
                .spawn(move || run_batches(&shared, &current, &result_tx, &stop, &run))
                .unwrap_or_else(|error| panic!("failed to start the {name} worker: {error}"))
        };
        Self::assemble(shared, results, current, stop, vec![thread])
    }

    fn spawn(
        name: &str,
        threads: usize,
        queueing: Queueing,
        capacity: Option<usize>,
        run: impl Fn(Req) -> Resp + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::new(capacity));
        let current: Current<K> = Arc::new(Mutex::new(HashMap::new()));
        let (result_tx, results) = mpsc::channel::<Settled<K, Resp>>();
        let stop = Arc::new(AtomicBool::new(false));
        let run = Arc::new(run);
        let handles = (0..threads)
            .map(|_| {
                let shared = Arc::clone(&shared);
                let current = Arc::clone(&current);
                let result_tx = result_tx.clone();
                let run = Arc::clone(&run);
                thread::Builder::new()
                    .name(name.into())
                    .spawn(move || {
                        run_jobs(&shared, &current, &result_tx, queueing, run.as_ref());
                    })
                    .unwrap_or_else(|error| panic!("failed to start the {name} worker: {error}"))
            })
            .collect();
        Self::assemble(shared, results, current, stop, handles)
    }

    fn assemble(
        shared: Arc<Shared<K, Req>>,
        results: Receiver<Settled<K, Resp>>,
        current: Current<K>,
        stop: Arc<AtomicBool>,
        threads: Vec<thread::JoinHandle<()>>,
    ) -> Self {
        Self {
            shared,
            results,
            current,
            pending: HashMap::new(),
            next_generation: 0,
            stop,
            threads,
            join_on_drop: true,
        }
    }

    /// Stops joining the threads when the worker is dropped. A thread still
    /// running a request then finishes in the background, so the drop does not
    /// wait for a read that may take a long time. Its result is dropped.
    pub(crate) fn detach(&mut self) {
        self.join_on_drop = false;
    }

    /// Starts `req` for `key` in the foreground lane, superseding any request
    /// for that key still in flight. Returns false, and changes nothing, when
    /// the queue refuses the request: the lane is full, or the worker is closed.
    pub(crate) fn request(&mut self, key: K, req: Req) -> bool {
        self.enqueue(key, req, Lane::Foreground)
    }

    /// Like `request`, but the request waits in the background lane until a
    /// thread is free and no foreground request is queued. `promote` moves it.
    pub(crate) fn request_background(&mut self, key: K, req: Req) -> bool {
        self.enqueue(key, req, Lane::Background)
    }

    fn enqueue(&mut self, key: K, req: Req, lane: Lane) -> bool {
        let generation = self.next_generation + 1;
        // The generation is recorded before the job is queued, so a thread that
        // takes it at once finds it current.
        let previous = self
            .current
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(key.clone(), generation);
        let job = Job {
            key: key.clone(),
            generation,
            req,
        };
        if !self.shared.push(job, lane) {
            let mut current = self
                .current
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match previous {
                Some(previous) => current.insert(key, previous),
                None => current.remove(&key),
            };
            return false;
        }
        self.next_generation = generation;
        self.pending.insert(key, generation);
        true
    }

    /// Moves the queued background request for `key` to the foreground lane.
    /// Returns false when `key` has no request waiting in the background lane.
    pub(crate) fn promote(&mut self, key: &K) -> bool
    where
        K: PartialEq,
    {
        match self.pending.get(key).copied() {
            Some(generation) => self.shared.promote(key, generation),
            None => false,
        }
    }

    /// Drops the pending request for `key`. Its result, when it arrives, is discarded.
    pub(crate) fn cancel(&mut self, key: &K) {
        self.pending.remove(key);
        self.current
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(key);
    }

    /// Drops every pending request whose key `should_cancel` accepts.
    pub(crate) fn cancel_where(&mut self, mut should_cancel: impl FnMut(&K) -> bool) {
        let cancelled: Vec<K> = self
            .pending
            .keys()
            .filter(|key| should_cancel(key))
            .cloned()
            .collect();
        for key in &cancelled {
            self.cancel(key);
        }
    }

    /// Drops every pending request.
    pub(crate) fn cancel_all(&mut self) {
        self.pending.clear();
        self.current
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    pub(crate) fn is_pending(&self, key: &K) -> bool {
        self.pending.contains_key(key)
    }

    // Read by tests, to check what is in flight through the owner's interface.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pending_keys(&self) -> impl Iterator<Item = &K> {
        self.pending.keys()
    }

    /// The number of requests still waiting for a result or a skip. Comparing it
    /// before and after `drain` shows whether a request settled without a result.
    pub(crate) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Returns the results that arrived for current generations, one per key.
    /// Results for superseded or cancelled requests are dropped. A skipped
    /// request settles its key without a result.
    pub(crate) fn drain(&mut self) -> Vec<(K, Resp)> {
        let mut results = Vec::new();
        while let Ok((key, generation, response)) = self.results.try_recv() {
            if is_current(&self.current, &key, generation) {
                self.pending.remove(&key);
                if let Some(response) = response {
                    results.push((key, response));
                }
            }
        }
        results
    }
}

/// Runs jobs one at a time, as a thread of a `Worker`.
fn run_jobs<K, Req, Resp>(
    shared: &Shared<K, Req>,
    current: &Current<K>,
    results: &Sender<Settled<K, Resp>>,
    queueing: Queueing,
    run: &(impl Fn(Req) -> Resp + ?Sized),
) where
    K: Hash + Eq + Clone,
{
    while let Some(mut job) = shared.take() {
        if queueing == Queueing::Latest {
            while let Some(newer) = shared.try_take_foreground() {
                if results.send((job.key, job.generation, None)).is_err() {
                    return;
                }
                job = newer;
            }
        }
        // A request superseded or cancelled while it waited is skipped.
        if !is_current(current, &job.key, job.generation) {
            if results.send((job.key, job.generation, None)).is_err() {
                return;
            }
            continue;
        }
        let response = run(job.req);
        // The worker has been dropped, so nothing wants the result.
        if results
            .send((job.key, job.generation, Some(response)))
            .is_err()
        {
            return;
        }
    }
}

fn run_batches<K, Req, Resp>(
    shared: &Shared<K, Req>,
    current: &Current<K>,
    results: &Sender<Settled<K, Resp>>,
    stop: &Arc<AtomicBool>,
    run: &impl Fn(Vec<Req>, &Arc<AtomicBool>) -> Vec<Resp>,
) where
    K: Hash + Eq + Clone,
{
    while let Some(first) = shared.take() {
        let mut batch = vec![first];
        while let Some(next) = shared.try_take_foreground() {
            batch.push(next);
        }
        let mut settles = Vec::with_capacity(batch.len());
        let mut batch_requests = Vec::with_capacity(batch.len());
        for job in batch {
            settles.push((job.key, job.generation));
            batch_requests.push(job.req);
        }
        let mut responses = run(batch_requests, stop).into_iter();
        for (key, generation) in settles {
            // A response that is missing settles its request as skipped.
            let response = responses.next();
            let response = if is_current(current, &key, generation) {
                response
            } else {
                None
            };
            if results.send((key, generation, response)).is_err() {
                return;
            }
        }
        if stop.load(Ordering::Acquire) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Worker;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    /// Drains `worker` until `done` accepts the results so far, or a timeout passes.
    fn collect<K, Req, Resp>(
        worker: &mut Worker<K, Req, Resp>,
        mut done: impl FnMut(&[(K, Resp)]) -> bool,
    ) -> Vec<(K, Resp)>
    where
        K: std::hash::Hash + Eq + Clone + Send + 'static,
        Req: Send + 'static,
        Resp: Send + 'static,
    {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut results = Vec::new();
        loop {
            results.extend(worker.drain());
            if done(&results) || Instant::now() > deadline {
                return results;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn echo() -> Worker<&'static str, u32, u32> {
        Worker::new("test-worker", |value: u32| value * 10)
    }

    #[test]
    fn superseded_request_result_is_never_returned() {
        let mut worker = echo();
        worker.request("a", 1);
        worker.request("a", 2);
        let results = collect(&mut worker, |results| {
            results.iter().any(|(k, _)| *k == "a")
        });
        // Give the superseded request time to finish, then drain again.
        std::thread::sleep(Duration::from_millis(50));
        let late = worker.drain();
        assert_eq!(results, vec![("a", 20)]);
        assert!(late.is_empty(), "superseded result leaked: {late:?}");
    }

    #[test]
    fn cancelled_request_result_is_never_returned() {
        let mut worker = echo();
        worker.request("a", 1);
        worker.cancel(&"a");
        assert!(!worker.is_pending(&"a"));
        std::thread::sleep(Duration::from_millis(50));
        assert!(worker.drain().is_empty(), "cancelled result leaked");
    }

    #[test]
    fn drain_returns_each_keys_latest_result_once() {
        let mut worker = echo();
        worker.request("a", 1);
        worker.request("b", 2);
        let results = collect(&mut worker, |results| results.len() == 2);
        assert_eq!(results.len(), 2);
        assert!(results.contains(&("a", 10)));
        assert!(results.contains(&("b", 20)));
        assert!(worker.drain().is_empty(), "a result was returned twice");
    }

    #[test]
    fn request_for_a_new_key_does_not_disturb_a_pending_one() {
        let mut worker = echo();
        worker.request("a", 1);
        worker.request("b", 2);
        assert!(
            worker.is_pending(&"a"),
            "a is still pending after b was requested"
        );
        let results = collect(&mut worker, |results| results.len() == 2);
        let mut keys: Vec<_> = results.iter().map(|(k, _)| *k).collect();
        keys.sort();
        assert_eq!(keys, vec!["a", "b"]);
        assert!(!worker.is_pending(&"a"));
        assert!(!worker.is_pending(&"b"));
    }

    #[test]
    fn coalescing_runs_only_the_newest_queued_request() {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = std::sync::Mutex::new(gate_rx);
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let mut worker = Worker::coalescing("test-coalescing", move |value: u32| {
            if value == 1 {
                // Hold the first request until the others are queued behind it.
                let _ = started_tx.send(());
                let _ = gate_rx.lock().unwrap().recv();
            }
            value * 10
        });
        worker.request("a", 1);
        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the first request should start before the others are queued");
        worker.request("b", 2);
        worker.request("c", 3);
        gate_tx.send(()).unwrap();
        let results = collect(&mut worker, |results| {
            results.iter().any(|(k, _)| *k == "c")
        });
        let mut keys: Vec<_> = results.iter().map(|(k, _)| *k).collect();
        keys.sort();
        assert_eq!(
            keys,
            vec!["a", "c"],
            "b was queued behind a and then superseded by c"
        );
        assert!(!worker.is_pending(&"a"));
        assert!(
            !worker.is_pending(&"b"),
            "a skipped request must settle its key"
        );
        assert!(!worker.is_pending(&"c"));
        assert_eq!(worker.pending_len(), 0);
    }

    #[test]
    fn bounded_worker_refuses_requests_beyond_its_capacity() {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = std::sync::Mutex::new(gate_rx);
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let mut worker = Worker::bounded("test-bounded", 1, move |value: u32| {
            if value == 1 {
                let _ = started_tx.send(());
                let _ = gate_rx.lock().unwrap().recv();
            }
            value * 10
        });
        assert!(worker.request("a", 1));
        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the first request should start");
        assert!(worker.request("b", 2), "one request may wait in the queue");
        assert!(
            !worker.request("c", 3),
            "a full queue must refuse the request"
        );
        assert!(!worker.is_pending(&"c"), "a refused key is not pending");
        gate_tx.send(()).unwrap();
        let results = collect(&mut worker, |results| results.len() == 2);
        let mut keys: Vec<_> = results.iter().map(|(k, _)| *k).collect();
        keys.sort();
        assert_eq!(keys, vec!["a", "b"]);
        assert!(
            worker.request("c", 3),
            "a drained queue accepts requests again"
        );
    }

    #[test]
    fn cancel_where_drops_only_the_matching_keys() {
        let mut worker = echo();
        worker.request("a", 1);
        worker.request("b", 2);
        worker.cancel_where(|key| *key == "a");
        assert!(!worker.is_pending(&"a"));
        assert!(worker.is_pending(&"b"));
        let results = collect(&mut worker, |results| !results.is_empty());
        assert_eq!(results, vec![("b", 20)]);
    }

    #[test]
    fn drop_waits_for_the_job_in_flight_and_then_stops_the_thread() {
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let mut worker = Worker::new("test-drop", move |()| {
            let _ = started_tx.send(());
            std::thread::sleep(Duration::from_millis(50));
            let _ = done_tx.send(());
        });
        worker.request("a", ());
        started_rx.recv().unwrap();
        drop(worker);
        // The job that was running when the worker dropped has finished.
        assert!(
            done_rx.try_recv().is_ok(),
            "drop returned before the job finished"
        );
    }

    #[test]
    fn batched_worker_runs_requests_queued_together_as_one_batch() {
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = std::sync::Mutex::new(gate_rx);
        let (sizes_tx, sizes_rx) = mpsc::channel::<usize>();
        let mut worker = Worker::batched("test-batched", move |requests: Vec<u32>, _stop| {
            if requests.contains(&1) {
                // Hold the first batch until the others are queued behind it.
                let _ = started_tx.send(());
                let _ = gate_rx.lock().unwrap().recv();
            }
            let _ = sizes_tx.send(requests.len());
            requests.iter().map(|value| value * 10).collect()
        });
        worker.request("a", 1);
        started_rx.recv().unwrap();
        worker.request("b", 2);
        worker.request("c", 3);
        gate_tx.send(()).unwrap();
        let mut results = collect(&mut worker, |results| results.len() == 3);
        results.sort();
        assert_eq!(results, vec![("a", 10), ("b", 20), ("c", 30)]);
        assert_eq!(sizes_rx.recv().unwrap(), 1, "the first batch holds only a");
        assert_eq!(sizes_rx.recv().unwrap(), 2, "b and c ran as one batch");
        assert_eq!(worker.pending_len(), 0);
    }

    /// A worker whose first request holds until `gate` is sent, and which logs
    /// the value of every request it runs.
    type Log = Arc<Mutex<Vec<u32>>>;

    fn gated_logger() -> (
        Worker<&'static str, u32, u32>,
        mpsc::Sender<()>,
        Log,
        mpsc::Receiver<()>,
    ) {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let gate_rx = Mutex::new(gate_rx);
        let log = Arc::new(Mutex::new(Vec::new()));
        let run_log = Arc::clone(&log);
        let worker = Worker::new("test-gated", move |value: u32| {
            if value == 1 {
                let _ = started_tx.send(());
                let _ = gate_rx.lock().unwrap().recv();
            }
            run_log.lock().unwrap().push(value);
            value * 10
        });
        (worker, gate_tx, log, started_rx)
    }

    #[test]
    fn foreground_requests_run_before_queued_background_ones() {
        let (mut worker, gate, log, started) = gated_logger();
        worker.request("a", 1);
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.request_background("b", 2);
        worker.request("c", 3);
        gate.send(()).unwrap();
        collect(&mut worker, |results| results.len() == 3);
        assert_eq!(*log.lock().unwrap(), vec![1, 3, 2]);
    }

    #[test]
    fn promote_moves_a_queued_background_request_into_the_foreground_lane() {
        let (mut worker, gate, log, started) = gated_logger();
        worker.request("a", 1);
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.request_background("b", 2);
        assert!(worker.promote(&"b"), "b is queued in the background lane");
        worker.request("c", 3);
        gate.send(()).unwrap();
        collect(&mut worker, |results| results.len() == 3);
        assert_eq!(
            *log.lock().unwrap(),
            vec![1, 2, 3],
            "promoted b runs before c"
        );
        assert!(!worker.promote(&"b"), "nothing is left to promote");
    }

    #[test]
    fn a_queued_request_superseded_before_it_runs_is_skipped() {
        let (mut worker, gate, log, started) = gated_logger();
        worker.request("a", 1);
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.request("b", 2);
        worker.request("b", 3);
        gate.send(()).unwrap();
        let results = collect(&mut worker, |results| results.len() == 2);
        assert_eq!(
            *log.lock().unwrap(),
            vec![1, 3],
            "the superseded value 2 never ran"
        );
        let mut keys: Vec<_> = results.iter().map(|(k, _)| *k).collect();
        keys.sort();
        assert_eq!(keys, vec!["a", "b"]);
        assert_eq!(worker.pending_len(), 0);
    }

    #[test]
    fn a_pool_runs_requests_at_the_same_time() {
        // Each request waits at a barrier for the other, so the test only
        // finishes if both run at once.
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let shared = Arc::clone(&barrier);
        let mut worker = Worker::pooled("test-pool", 2, move |value: u32| {
            shared.wait();
            value
        });
        worker.request("a", 1);
        worker.request("b", 2);
        let results = collect(&mut worker, |results| results.len() == 2);
        assert_eq!(results.len(), 2, "both requests should finish together");
    }

    #[test]
    fn a_detached_worker_does_not_wait_for_a_running_request_on_drop() {
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate_rx = Mutex::new(gate_rx);
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let mut worker = Worker::new("test-detached", move |value: u32| {
            let _ = started_tx.send(());
            let _ = gate_rx.lock().unwrap().recv();
            value
        });
        worker.request("a", 1);
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.detach();
        let dropped = Instant::now();
        drop(worker);
        assert!(
            dropped.elapsed() < Duration::from_secs(2),
            "drop waited for the running request"
        );
        let _ = gate_tx.send(());
    }
}
