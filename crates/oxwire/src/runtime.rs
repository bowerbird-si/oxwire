//! Runtime sizing and render admission.

use oxblade::engine::{Limits, SharedBudget, UNLIMITED_WORK_LIMIT};
use std::{
    collections::HashMap,
    future::Future,
    ops::Deref,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    runtime::{Builder, Handle, Id, Runtime, RuntimeFlavor},
    sync::{Notify, Semaphore},
    time::{Instant, timeout_at},
};

use crate::{OxwireConfig, Result};

const DEFAULT_BLOCKING: usize = 512;
static POOLS: Mutex<Option<HashMap<Id, Weak<Pool>>>> = Mutex::new(None);

/// An Oxwire-sized Tokio runtime. Keep it alive while serving requests.
///
/// ```no_run
/// let mut builder = tokio::runtime::Builder::new_multi_thread();
/// builder.worker_threads(4).enable_all();
/// let runtime = oxwire::build_runtime(builder, 64)?;
/// runtime.block_on(async { /* boot and serve your application here */ });
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct RenderRuntime {
    runtime: Runtime,
    _pool: Arc<Pool>,
}

impl Deref for RenderRuntime {
    type Target = Runtime;

    fn deref(&self) -> &Runtime {
        &self.runtime
    }
}

impl Drop for RenderRuntime {
    fn drop(&mut self) {
        if let Ok(mut pools) = POOLS.lock()
            && let Some(pools) = pools.as_mut()
        {
            pools.remove(&self.runtime.handle().id());
        }
    }
}

/// Set the blocking capacity on a custom Tokio builder, build it, and
/// register its actual capacity for Oxwire admission.
///
/// Use a multi-thread builder with timers and I/O enabled. Laravel's standard
/// launcher does not need this helper. It uses Tokio's default pool size.
///
/// ```
/// let mut builder = tokio::runtime::Builder::new_multi_thread();
/// builder.worker_threads(2).enable_all();
/// let _runtime = oxwire::build_runtime(builder, 8)?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn build_runtime(mut builder: Builder, max_blocking_threads: usize) -> std::io::Result<RenderRuntime> {
    if max_blocking_threads == 0 {
        return Err(std::io::Error::other("Oxwire blocking capacity must be nonzero"));
    }
    let runtime = builder.max_blocking_threads(max_blocking_threads).build()?;
    let pool = Arc::new(Pool::new(runtime.handle(), max_blocking_threads));
    POOLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(runtime.handle().id(), Arc::downgrade(&pool));
    Ok(RenderRuntime { runtime, _pool: pool })
}

struct Pool {
    blocking: usize,
    workers: usize,
    counts: Mutex<Counts>,
    render_queue: Semaphore,
    blocking_queue: Semaphore,
    render_capacity: Notify,
    blocking_capacity: Notify,
}

#[derive(Default)]
struct Counts {
    renders: usize,
    blocking: usize,
}

impl Pool {
    fn new(handle: &Handle, blocking: usize) -> Self {
        Self {
            blocking,
            workers: handle.metrics().num_workers(),
            counts: Mutex::default(),
            render_queue: Semaphore::new(1),
            blocking_queue: Semaphore::new(1),
            render_capacity: Notify::new(),
            blocking_capacity: Notify::new(),
        }
    }

    fn current(handle: &Handle) -> Arc<Self> {
        let mut registry = POOLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let pools = registry.get_or_insert_with(HashMap::new);
        pools.retain(|_, entry| entry.strong_count() > 0);
        if let Some(pool) = pools.get(&handle.id()).and_then(Weak::upgrade) {
            return pool;
        }
        let pool = Arc::new(Self::new(handle, DEFAULT_BLOCKING));
        pools.insert(handle.id(), Arc::downgrade(&pool));
        pool
    }

    fn reserve(self: &Arc<Self>, kind: Kind, cap: usize) -> Option<Reservation> {
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let used = counts.renders + counts.blocking;
        // Deliberately reserve worker headroom again inside the configured
        // blocking budget, in addition to Tokio's own worker slots. A render
        // must also leave at least one slot for real blocking work.
        let available = self.blocking.saturating_sub(self.workers);
        match kind {
            Kind::Render if counts.renders < cap && used + 1 < available => counts.renders += 1,
            Kind::Blocking if used < available => counts.blocking += 1,
            _ => return None,
        }
        Some(Reservation {
            pool: self.clone(),
            kind,
        })
    }

    async fn acquire(self: &Arc<Self>, kind: Kind, cap: usize, deadline: Instant) -> Result<Reservation> {
        let expired = || {
            laravel::abort(match kind {
                Kind::Render => 503,
                Kind::Blocking => 504,
            })
        };
        let (queue, changed) = match kind {
            Kind::Render => (&self.render_queue, &self.render_capacity),
            Kind::Blocking => (&self.blocking_queue, &self.blocking_capacity),
        };
        // At most the head of each FIFO watches capacity. Blocking work
        // has its own queue so a render cannot block the jobs it awaits.
        let (turn, waited) = if let Ok(turn) = queue.try_acquire() {
            (turn, false)
        } else {
            let turn = timeout_at(deadline, queue.acquire())
                .await
                .map_err(|_| expired())?
                .map_err(|_| expired())?;
            (turn, true)
        };
        let _turn = turn;
        if !waited && let Some(permit) = self.reserve(kind, cap) {
            return Ok(permit);
        }
        loop {
            let change = changed.notified();
            tokio::pin!(change);
            change.as_mut().enable();
            if Instant::now() >= deadline {
                return Err(expired());
            }
            if let Some(permit) = self.reserve(kind, cap) {
                return Ok(permit);
            }
            timeout_at(deadline, change).await.map_err(|_| expired())?;
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Render,
    Blocking,
}

struct Reservation {
    pool: Arc<Pool>,
    kind: Kind,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut counts = self
            .pool
            .counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.kind {
            Kind::Render => counts.renders -= 1,
            Kind::Blocking => counts.blocking -= 1,
        }
        drop(counts);
        self.pool.render_capacity.notify_one();
        self.pool.blocking_capacity.notify_one();
    }
}

pub(crate) struct Admission {
    pool: Arc<Pool>,
    runtime: Id,
    cap: usize,
    wait: Duration,
    timeout: Duration,
    blade_limits: Limits,
}

fn runtime_error() -> laravel::Error {
    laravel::abort_with(
        500,
        "Oxwire must boot and render on the same multi-thread Tokio runtime. Use Application::run or oxwire::build_runtime with Builder::new_multi_thread. In tests use oxwire::test::run.",
    )
}

pub(crate) fn render_handle() -> Result<Handle> {
    Handle::try_current()
        .ok()
        .filter(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread)
        .ok_or_else(runtime_error)
}

impl Admission {
    pub(crate) fn boot(config: &OxwireConfig, target: &OnceLock<Self>) -> Result<()> {
        // The framework also boots providers for non-rendering console commands.
        let handle = Handle::try_current().map_err(|_| runtime_error())?;
        if let Some(admission) = target.get() {
            return admission.check_handle(&handle);
        }
        let pool = Pool::current(&handle);
        for (setting, duration) in [
            ("admission_timeout", config.admission_timeout),
            ("render_timeout", config.render_timeout),
        ] {
            if duration.is_zero() {
                return Err(laravel::abort_with(
                    500,
                    format!("Oxwire {setting} must be greater than zero"),
                ));
            }
        }
        for (setting, value) in [
            ("work_limit", config.work_limit),
            ("max_output_bytes", Some(config.max_output_bytes)),
            ("max_blade_iterations", Some(config.max_blade_iterations)),
            ("max_blade_expansions", Some(config.max_blade_expansions)),
        ] {
            if value == Some(0) {
                return Err(laravel::abort_with(
                    500,
                    format!("Oxwire {setting} must be greater than zero"),
                ));
            }
        }
        let max_cap = pool.blocking.saturating_sub(pool.workers.saturating_add(1));
        let cap = config
            .render_concurrency
            .unwrap_or((pool.blocking / 2).min(max_cap));
        if cap == 0 || cap > max_cap {
            return Err(laravel::abort_with(
                500,
                "Invalid Oxwire render concurrency: leave at least worker_threads + 1 blocking slots free",
            ));
        }
        let _ = target.set(Self {
            pool,
            runtime: handle.id(),
            cap,
            wait: config.admission_timeout,
            timeout: config.render_timeout,
            blade_limits: Limits::default()
                .with_output(config.max_output_bytes)
                .with_iterations(config.max_blade_iterations)
                .with_expansion(config.max_blade_expansions)
                // No extra request-wide work cap by default. Blade still applies
                // its configured ceiling to each render using this shared budget.
                .with_work(config.work_limit.unwrap_or(UNLIMITED_WORK_LIMIT)),
        });
        target.get().ok_or_else(runtime_error)?.check_handle(&handle)
    }

    fn check_handle(&self, handle: &Handle) -> Result<()> {
        if handle.id() != self.runtime {
            return Err(runtime_error());
        }
        Ok(())
    }

    pub(crate) fn check_runtime(&self) -> Result<()> {
        self.check_handle(&render_handle()?)
    }

    pub(crate) async fn run<T>(&self, future: impl Future<Output = Result<T>>) -> Result<T> {
        self.check_runtime()?;
        let permit = self
            .pool
            .acquire(Kind::Render, self.cap, Instant::now() + self.wait)
            .await?;
        let deadline = Instant::now() + self.timeout;
        let budget = SharedBudget::new(self.blade_limits);
        let poison = RequestPoison::current();
        ACTIVE
            .scope(
                permit,
                DEADLINE.scope(
                    deadline,
                    BLADE_BUDGET.scope(budget, REQUEST_POISON.scope(poison, stage(future))),
                ),
            )
            .await
    }
}

tokio::task_local! {
    static ACTIVE: Reservation;
    static DEADLINE: Instant;
    pub(crate) static BLADE_BUDGET: SharedBudget;
    static LIFECYCLE: ();
    pub(crate) static REQUEST_POISON: RequestPoison;
}

#[derive(Clone, Default)]
pub(crate) struct RequestPoison(Arc<AtomicBool>);

impl RequestPoison {
    pub(crate) fn current() -> Self {
        REQUEST_POISON.try_with(Clone::clone).unwrap_or_default()
    }

    pub(crate) fn trip(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_tripped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_tripped() {
            Err(laravel::abort(413))
        } else {
            Ok(())
        }
    }
}

pub(crate) fn poison_request() {
    let _ = REQUEST_POISON.try_with(RequestPoison::trip);
}

pub(crate) fn check_request_poison() -> Result<()> {
    REQUEST_POISON.try_with(RequestPoison::check).unwrap_or(Ok(()))
}

// All application callback adapters use this gate on both sides. A callback
// may catch its own error, but cannot clear the request's poison bit.
pub(crate) fn callback_gate<T>(result: Result<T>) -> Result<T> {
    check_request_poison()?;
    result
}

#[doc(hidden)]
pub fn user_callback<T>(call: impl FnOnce() -> T) -> Result<T> {
    callback_gate(Ok(()))?;
    callback_gate(Ok(call()))
}

#[doc(hidden)]
pub async fn user_callback_async<T>(call: impl Future<Output = T>) -> Result<T> {
    callback_gate(Ok(()))?;
    callback_gate(Ok(call.await))
}

fn deadline() -> Result<Instant> {
    DEADLINE
        .try_with(|deadline| *deadline)
        .map_err(|_| laravel::abort_with(500, "Oxwire render entered without admission"))
}

pub(crate) fn check() -> Result<()> {
    if Instant::now() >= deadline()? {
        return Err(laravel::abort(504));
    }
    Ok(())
}

async fn stage<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    check_request_poison()?;
    check()?;
    let result = timeout_at(deadline()?, future)
        .await
        .map_err(|_| laravel::abort(504))?;
    check_request_poison()?;
    check()?;
    result
}

/// Render permits and blocking-capacity tokens held on the current runtime,
/// or `None` when admission never sized it.
#[cfg(fuzzing)]
pub(crate) fn in_use() -> Option<(usize, usize)> {
    let id = Handle::current().id();
    let pool = POOLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()?
        .get(&id)?
        .upgrade()?;
    let counts = pool
        .counts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some((counts.renders, counts.blocking))
}

pub(crate) fn in_lifecycle() -> bool {
    LIFECYCLE.try_with(|_| ()).is_ok()
}

pub(crate) fn sync_lifecycle<T>(run: impl FnOnce() -> T) -> T {
    LIFECYCLE.sync_scope((), run)
}

pub(crate) fn wait<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    check()?;
    Handle::current().block_on(LIFECYCLE.scope((), crate::stream::connected_stage(stage(future))))
}

pub(crate) fn in_place<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    check()?;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tokio::task::block_in_place(run)))
        .map_err(|panic| {
            tracing::error!(message = panic_message(panic.as_ref()), "Oxwire render panicked");
            laravel::abort(500)
        })?;
    check()?;
    result
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload")
}

/// Run blocking work from an admitted Oxwire hook without losing track of its
/// capacity when the render times out. The reservation lasts until the job exits.
///
/// ```no_run
/// # async fn mount() -> oxwire::Result<()> {
/// let contents = oxwire::spawn_blocking(|| std::fs::read("example.txt")).await?;
/// # let _ = contents;
/// # Ok(())
/// # }
/// ```
pub async fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    check_request_poison()?;
    let deadline = deadline()?;
    let poison = RequestPoison::current();
    let blade = BLADE_BUDGET.with(Clone::clone);
    let lifecycle = in_lifecycle();
    let pool = ACTIVE
        .try_with(|permit| permit.pool.clone())
        .map_err(|_| laravel::abort_with(500, "Oxwire blocking work requires render admission"))?;
    let token = pool.acquire(Kind::Blocking, 0, deadline).await?;
    stage(async {
        tokio::task::spawn_blocking(move || {
            let _token = token;
            REQUEST_POISON.sync_scope(poison, || {
                BLADE_BUDGET.sync_scope(blade, || {
                    DEADLINE.sync_scope(deadline, || {
                        check()?;
                        if lifecycle {
                            sync_lifecycle(|| user_callback(work))
                        } else {
                            user_callback(work)
                        }
                    })
                })
            })
        })
        .await
        .map_err(|error| laravel::Error::new(500, error))?
    })
    .await
}

/// Run an in-process test on an admitted multi-thread runtime.
///
/// Unlike running a test future directly on the runtime's entry thread, the
/// spawned task exercises the same scheduler handoff as a server request.
/// Call this helper from a plain `#[test]`.
///
/// ```
/// oxwire::test::run(async {
///     assert!(tokio::task::try_id().is_some());
/// });
/// ```
pub fn run_test<F: Future + Send + 'static>(future: F) -> F::Output
where
    F::Output: Send + 'static,
{
    let mut builder = Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    let runtime = build_runtime(builder, 32).unwrap_or_else(|error| panic!("{error}"));
    runtime.block_on(async {
        match tokio::spawn(future).await {
            Ok(output) => output,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(error) => panic!("{error}"),
        }
    })
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[crate::component(template = "<i>callback registry</i>")]
    #[derive(Default, serde::Serialize, serde::Deserialize)]
    struct CallbackRegistry {
        stop_at: String,
        visited: Vec<String>,
    }

    impl CallbackRegistry {
        fn visit(&mut self, name: &str) -> &'static str {
            self.visited.push(name.to_owned());
            if self.stop_at == name {
                poison_request();
            }
            "return true"
        }
    }

    #[crate::actions]
    impl CallbackRegistry {
        #[js]
        fn first(&mut self) -> &'static str {
            self.visit("first")
        }

        #[js]
        fn middle(&mut self) -> &'static str {
            self.visit("middle")
        }

        #[js]
        fn last(&mut self) -> &'static str {
            self.visit("last")
        }

        #[computed]
        fn first_computed(&self) -> bool {
            poison_request();
            true
        }

        #[computed]
        fn second_computed(&self) -> bool {
            poison_request();
            true
        }
    }

    #[test]
    fn generated_registries_cannot_bypass_the_callback_gate() {
        use crate::Component as _;

        let js = CallbackRegistry::__OXWIRE_JS;
        assert_eq!(js.len(), 3);
        for (index, &(name, _)) in js.iter().enumerate() {
            let mut state = CallbackRegistry {
                stop_at: name.to_owned(),
                ..Default::default()
            };
            let result = REQUEST_POISON.sync_scope(RequestPoison::default(), || state.__client_js());
            assert_eq!(result.unwrap_err().status(), 413, "{name}");
            assert!(
                state
                    .visited
                    .iter()
                    .map(String::as_str)
                    .eq(js[..=index].iter().map(|(name, _)| *name))
            );
        }

        let computed = CallbackRegistry::__computed();
        assert_eq!(computed.len(), 2);
        for (spec, callback) in computed {
            let state = CallbackRegistry::default();
            let result = REQUEST_POISON.sync_scope(RequestPoison::default(), || callback(&state));
            assert_eq!(result.unwrap_err().status(), 413, "{}", spec.name);
        }
    }

    #[test]
    fn blocking_callback_inherits_poison_and_does_not_start_later_work() -> Result<()> {
        run_test(async {
            let admission = OnceLock::new();
            Admission::boot(&OxwireConfig::default(), &admission)?;
            let admission = admission
                .get()
                .unwrap_or_else(|| panic!("missing runtime admission"));
            let result = admission
                .run(async {
                    let error = spawn_blocking(|| {
                        assert!(BLADE_BUDGET.try_with(|_| ()).is_ok());
                        assert!(check().is_ok());
                        poison_request();
                    })
                    .await
                    .unwrap_err();
                    assert_eq!(error.status(), 413);
                    let later = spawn_blocking::<()>(|| panic!("poisoned blocking callback ran")).await;
                    assert_eq!(later.unwrap_err().status(), 413);
                    Ok(())
                })
                .await;
            assert_eq!(result.unwrap_err().status(), 413);
            Ok(())
        })
    }

    #[test]
    fn idle_admission_tries_capacity_before_checking_deadline() -> Result<()> {
        run_test(async {
            tokio::time::timeout(Duration::from_secs(10), async {
                let pool = Arc::new(Pool::new(&Handle::current(), 8));
                let expired = Instant::now() - Duration::from_secs(1);
                let held = pool.acquire(Kind::Render, 1, expired).await?;
                let rejected = pool.acquire(Kind::Render, 1, expired).await;
                assert!(matches!(rejected, Err(error) if error.status() == 503));
                drop(held);
                assert!(pool.acquire(Kind::Render, 1, expired).await.is_ok());
                Ok(())
            })
            .await
            .unwrap_or_else(|_| panic!("admission scenario exceeded its outer timeout"))
        })
    }

    #[test]
    fn waiters_are_admitted_in_arrival_order_even_when_polled_backwards() -> Result<()> {
        run_test(async {
            tokio::time::timeout(Duration::from_secs(10), async {
                let pool = Arc::new(Pool::new(&Handle::current(), 8));
                let limit = Instant::now() + Duration::from_secs(5);
                let held = pool.acquire(Kind::Render, 1, limit).await?;
                let first = pool.acquire(Kind::Render, 1, limit);
                let second = pool.acquire(Kind::Render, 1, limit);
                tokio::pin!(first, second);
                assert!(futures_util::poll!(&mut first).is_pending());
                assert!(futures_util::poll!(&mut second).is_pending());
                drop(held);
                assert!(futures_util::poll!(&mut second).is_pending());
                let first = first.await?;
                assert!(futures_util::poll!(&mut second).is_pending());
                drop(first);
                second.await?;
                Ok(())
            })
            .await
            .unwrap_or_else(|_| panic!("admission scenario exceeded its outer timeout"))
        })
    }

    #[test]
    fn panic_diagnostics_preserve_string_payloads() {
        assert_eq!(panic_message(&"fixture panic"), "fixture panic");
        assert_eq!(panic_message(&String::from("owned panic")), "owned panic");
        assert_eq!(panic_message(&42), "non-string panic payload");
    }
}
