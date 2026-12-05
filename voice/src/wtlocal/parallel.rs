//! 基于标准库的轻量常驻线程池。
//!
//! 原实现用 rayon，后来改为每次算子调用都 `std::thread::scope` 现起线程；
//! 40 层 Transformer 单次前向会触发数百次 `qgemm` / 卷积 / 注意力调用，现起线程开销显著，
//! 也让 `model.rs` 中的 `thread_local!` 临时缓冲无法跨次复用。
//!
//! 这里用纯 `std::sync::{Condvar, Mutex}` 懒建至多 3 个常驻后台线程（加上调用线程共最多 4 路），
//! 零外部依赖；未启用离线语音时不会起任何线程。

use std::any::Any;
use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

pub fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4)
}

thread_local! {
    /// 标记当前线程是否为线程池 worker，嵌套调用时直接串行执行避免死锁。
    static IN_POOL: Cell<bool> = const { Cell::new(false) };
}

struct Job {
    /// 指向调用者栈上闭包的指针；仅在本次 `Pool::run` 阻塞返回前有效。
    data: usize,
    /// 调用约定：`call(data, worker_id)`。
    call: unsafe fn(usize, usize),
    /// 本次参与工作的总路数（含调用线程 0，范围 `1..=max_workers`）。
    workers: usize,
    /// 当前批次编号（单调递增，区分不同批次唤醒）。
    generation: u64,
    /// 尚未结束的后台 worker 数（归零时通知主线程返回）。
    remaining: usize,
    /// 首个后台 worker 捕获到的 panic（返回主线程后重抛）。
    panic: Option<Box<dyn Any + Send>>,
}

struct Shared {
    state: Mutex<Job>,
    wake_workers: Condvar,
    wake_caller: Condvar,
}

struct Pool {
    /// 保证同一时刻只执行一个并行批次；并发竞争时回退串行，不阻塞也不死锁。
    run_lock: Mutex<()>,
    max_workers: usize,
    shared: Arc<Shared>,
}

impl Pool {
    fn global() -> &'static Pool {
        static POOL: OnceLock<Pool> = OnceLock::new();
        POOL.get_or_init(|| {
            let max_workers = threads().max(1);
            let shared = Arc::new(Shared {
                state: Mutex::new(Job {
                    data: 0,
                    call: noop_call,
                    workers: 1,
                    generation: 0,
                    remaining: 0,
                    panic: None,
                }),
                wake_workers: Condvar::new(),
                wake_caller: Condvar::new(),
            });
            // 后台常驻 max_workers - 1 个线程；调用线程本身充当 worker 0。
            // 仅按实际成功拉起的线程数计入 max_workers，避免线程创建失败时 wait 永久死锁。
            let mut active_workers = 1usize;
            for worker_id in 1..max_workers {
                let shared = Arc::clone(&shared);
                if std::thread::Builder::new()
                    .name(format!("archtype-asr-w{worker_id}"))
                    .spawn(move || worker_loop(shared, worker_id))
                    .is_ok()
                {
                    active_workers += 1;
                } else {
                    break;
                }
            }
            Pool {
                run_lock: Mutex::new(()),
                max_workers: active_workers,
                shared,
            }
        })
    }

    /// 用 `workers` 路（含调用线程自己）同步执行 `f(worker_id)`，等待全部完成后返回。
    fn run<F: Fn(usize) + Sync>(&self, workers: usize, f: &F) {
        let workers = workers.min(self.max_workers);
        if workers <= 1 || IN_POOL.with(Cell::get) {
            for id in 0..workers {
                f(id);
            }
            return;
        }
        let Ok(_guard) = self.run_lock.try_lock() else {
            for id in 0..workers {
                f(id);
            }
            return;
        };

        unsafe fn invoke<F: Fn(usize) + Sync>(data: usize, worker_id: usize) {
            let f = unsafe { &*(data as *const F) };
            f(worker_id);
        }

        let bg = workers - 1;
        {
            let mut job = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            job.data = (f as *const F) as usize;
            job.call = invoke::<F>;
            job.workers = workers;
            job.generation = job.generation.wrapping_add(1);
            job.remaining = bg;
            job.panic = None;
            self.shared.wake_workers.notify_all();
        }

        // 调用线程亲自跑 worker 0；即使 worker 0 panic 也要先等全部后台 worker 退出再重抛，
        // 严守栈上闭包指针的生命周期安全
        let caller_panic = panic::catch_unwind(AssertUnwindSafe(|| f(0))).err();

        let worker_panic = {
            let mut job = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            while job.remaining > 0 {
                job = self
                    .shared
                    .wake_caller
                    .wait(job)
                    .unwrap_or_else(|e| e.into_inner());
            }
            job.data = 0;
            job.call = noop_call;
            job.panic.take()
        };

        if let Some(payload) = caller_panic.or(worker_panic) {
            panic::resume_unwind(payload);
        }
    }
}

unsafe fn noop_call(_data: usize, _worker_id: usize) {}

fn worker_loop(shared: Arc<Shared>, worker_id: usize) {
    IN_POOL.with(|flag| flag.set(true));
    let mut seen_gen = 0u64;
    loop {
        let (data, call, active) = {
            let mut job = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            while job.generation == seen_gen {
                job = shared
                    .wake_workers
                    .wait(job)
                    .unwrap_or_else(|e| e.into_inner());
            }
            seen_gen = job.generation;
            (job.data, job.call, worker_id < job.workers)
        };
        if !active {
            continue;
        }
        let err = panic::catch_unwind(AssertUnwindSafe(|| unsafe { call(data, worker_id) })).err();
        let mut job = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(payload) = err {
            if job.panic.is_none() {
                job.panic = Some(payload);
            }
        }
        job.remaining -= 1;
        if job.remaining == 0 {
            shared.wake_caller.notify_one();
        }
    }
}

/// 按 `chunk` 切分后并行处理，回调拿到 (块序号, 块切片)。
///
/// `buf.len()` 不是 `chunk` 的整数倍时最后一块会更短，序号仍然连续。
pub fn for_each_chunk_mut<T: Send>(
    buf: &mut [T],
    chunk: usize,
    f: impl Fn(usize, &mut [T]) + Sync,
) {
    if chunk == 0 || buf.is_empty() {
        return;
    }
    let blocks = buf.len().div_ceil(chunk);
    let workers = threads().min(blocks);
    if workers <= 1 {
        for (i, c) in buf.chunks_mut(chunk).enumerate() {
            f(i, c);
        }
        return;
    }
    let per = blocks.div_ceil(workers);
    let stride = per * chunk;
    // 把互不重叠的切片转成原始地址，每个 worker 仅访问自己独占的一段
    let parts: Vec<(usize, usize)> = buf
        .chunks_mut(stride)
        .map(|part| (part.as_mut_ptr() as usize, part.len()))
        .collect();
    let active = parts.len();
    Pool::global().run(active, &|w| {
        let (ptr, len) = parts[w];
        // SAFETY: `parts` 来自 `buf.chunks_mut(stride)`，各段互不重叠且在 `Pool::run` 返回前有效。
        let part = unsafe { std::slice::from_raw_parts_mut(ptr as *mut T, len) };
        for (j, c) in part.chunks_mut(chunk).enumerate() {
            f(w * per + j, c);
        }
    });
}

/// 并行遍历 `0..n`，任务从共享计数器动态领取，适合长度不均的分块。
pub fn for_each_index<F: Fn(usize) + Sync>(n: usize, f: F) {
    if n == 0 {
        return;
    }
    let workers = threads().min(n);
    if workers <= 1 {
        for i in 0..n {
            f(i);
        }
        return;
    }
    let next = AtomicUsize::new(0);
    Pool::global().run(workers, &|_| loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= n {
            break;
        }
        f(i);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_cover_every_element_once() {
        let mut v: Vec<usize> = (0..1000).collect();
        let seen = std::sync::Mutex::new(Vec::new());
        for_each_chunk_mut(&mut v, 7, |i, c| {
            seen.lock().unwrap().push((i, c.len()));
            for x in c.iter_mut() {
                *x += 1;
            }
        });
        assert!(v.iter().enumerate().all(|(i, x)| *x == i + 1));
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.iter().map(|(_, n)| *n).sum::<usize>(), 1000);
    }

    #[test]
    fn index_visits_all() {
        let hit = std::sync::atomic::AtomicUsize::new(0);
        for_each_index(97, |_| {
            hit.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(hit.load(Ordering::Relaxed), 97);
    }

    #[test]
    fn nested_parallel_does_not_deadlock() {
        let hit = AtomicUsize::new(0);
        for_each_index(16, |_| {
            for_each_index(8, |_| {
                hit.fetch_add(1, Ordering::Relaxed);
            });
        });
        assert_eq!(hit.load(Ordering::Relaxed), 128);
    }
}
