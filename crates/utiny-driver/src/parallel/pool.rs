//! The size of the wave worker pool and the one-shot pool installation.

pub const MAX_JOBS: usize = 32;

pub fn effective_jobs(requested: usize) -> usize {
    if requested == 0 {
        std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1)
            .clamp(1, MAX_JOBS)
    } else {
        requested.clamp(1, MAX_JOBS)
    }
}

pub fn run_in_pool<T: Send>(jobs: usize, f: impl FnOnce() -> T + Send) -> T {
    let workers = effective_jobs(jobs);
    if workers <= 1 {
        return f();
    }
    match rayon::ThreadPoolBuilder::new().num_threads(workers).build() {
        Ok(pool) => pool.install(f),
        Err(_) => f(),
    }
}
