use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::fmt::{format_mb_per_sec, format_seconds, hex};

pub const WM_APP_STARTED: u32 = WM_APP + 1;
pub const WM_APP_PROGRESS: u32 = WM_APP + 2;
pub const WM_APP_ENTRY: u32 = WM_APP + 3;
pub const WM_APP_IDLE: u32 = WM_APP + 4;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum EntryKind {
    #[default]
    Ok,
    Folder,
    NotFound,
    Failed,
}

#[derive(Clone, Default)]
pub struct Entry {
    pub full_path: String,
    pub name: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub kind: EntryKind,
    pub error: String,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
    pub sha512: String,
    pub seconds: f64,
}

impl Entry {
    pub fn format_duration_text(&self) -> String {
        let mut text = format!("耗时 {}s", format_seconds(self.seconds));
        if self.seconds > 0.01 && self.size >= 1_048_576 {
            text.push('，');
            text.push_str(&format_mb_per_sec(self.size, self.seconds));
        }
        text
    }
}

pub struct MsgProgress {
    pub percent: i32,
    pub mbps: f64,
}

pub struct Shared {
    queue: Mutex<VecDeque<PathBuf>>,
    cancel: AtomicBool,
    hwnd: AtomicIsize,
}

impl Shared {
    pub fn new(hwnd: HWND) -> Arc<Self> {
        Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            cancel: AtomicBool::new(false),
            hwnd: AtomicIsize::new(hwnd as isize),
        })
    }

    pub fn enqueue(&self, paths: Vec<PathBuf>) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        for p in paths {
            q.push_back(p);
        }
    }

    pub fn queue_is_empty(&self) -> bool {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn reset_cancel(&self) {
        self.cancel.store(false, Ordering::SeqCst);
    }

    pub fn set_hwnd(&self, hwnd: HWND) {
        self.hwnd.store(hwnd as isize, Ordering::SeqCst);
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn hwnd_raw(&self) -> HWND {
        self.hwnd.load(Ordering::SeqCst) as HWND
    }

    fn post_boxed<T>(&self, msg: u32, val: T) {
        let raw = Box::into_raw(Box::new(val));
        let ok = unsafe { PostMessageW(self.hwnd_raw(), msg, 0, raw as isize) };
        if ok == 0 {
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }
}

pub fn spawn_worker(shared: Arc<Shared>) -> JoinHandle<()> {
    std::thread::spawn(move || worker_main(shared))
}

fn worker_main(shared: Arc<Shared>) {
    let mut stream_buf: Vec<u8> = Vec::new();
    loop {
        if shared.cancelled() {
            return;
        }
        let next = shared.queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        let Some(path) = next else {
            break;
        };
        if !process_path(&path, &shared, &mut stream_buf) {
            return;
        }
        if shared.cancelled() {
            return;
        }
    }
    if !shared.cancelled() {
        unsafe {
            PostMessageW(shared.hwnd_raw(), WM_APP_IDLE, 0, 0);
        }
    }
}

/// 返回 false 表示任务被取消（窗口正在关闭），不再继续处理队列。
fn process_path(input: &Path, shared: &Arc<Shared>, stream_buf: &mut Vec<u8>) -> bool {
    let full = std::path::absolute(input).unwrap_or_else(|_| input.to_path_buf());
    let full_str = full.to_string_lossy().into_owned();
    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| full_str.clone());

    let meta = match fs::metadata(&full) {
        Ok(m) => m,
        Err(_) => {
            let entry = Entry {
                full_path: full_str,
                name,
                kind: EntryKind::NotFound,
                ..Entry::default()
            };
            shared.post_boxed(WM_APP_ENTRY, entry);
            return true;
        }
    };

    if meta.is_dir() {
        let entry = Entry {
            full_path: full_str,
            name,
            kind: EntryKind::Folder,
            ..Entry::default()
        };
        shared.post_boxed(WM_APP_ENTRY, entry);
        return true;
    }

    let mut entry = Entry {
        full_path: full_str,
        name,
        size: meta.len(),
        modified: meta.modified().ok(),
        ..Entry::default()
    };

    // 先把文件信息发给界面，窗口马上显示“正在读取并计算…”卡片
    shared.post_boxed(WM_APP_STARTED, entry.clone());

    match compute_hashes(&full, entry.size, shared, stream_buf) {
        Ok(out) => {
            entry.md5 = out.md5;
            entry.sha1 = out.sha1;
            entry.sha256 = out.sha256;
            entry.sha512 = out.sha512;
            entry.seconds = out.seconds;
            shared.post_boxed(WM_APP_ENTRY, entry);
            true
        }
        Err(ComputeError::Cancelled) => false,
        Err(ComputeError::Failed(msg)) => {
            entry.kind = EntryKind::Failed;
            entry.error = msg;
            shared.post_boxed(WM_APP_ENTRY, entry);
            true
        }
    }
}

// ---------------------------------------------------------------------------
// 哈希计算
// ---------------------------------------------------------------------------

const CHUNK: usize = 4 * 1024 * 1024;
const READ_ALL_LIMIT: u64 = 4 * 1024 * 1024;
const TINY_LIMIT: usize = 32 * 1024;
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;

#[derive(Clone, Copy)]
enum Alg {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

const ALGS: [Alg; 4] = [Alg::Md5, Alg::Sha1, Alg::Sha256, Alg::Sha512];

enum Hasher {
    Md5(fast_md5::Md5),
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
    Sha512(ring::digest::Context),
}

impl Hasher {
    fn new(alg: Alg) -> Self {
        match alg {
            Alg::Md5 => Hasher::Md5(fast_md5::Md5::new()),
            Alg::Sha1 => Hasher::Sha1(<sha1::Sha1 as sha1::Digest>::new()),
            Alg::Sha256 => Hasher::Sha256(<sha2::Sha256 as sha2::Digest>::new()),
            Alg::Sha512 => Hasher::Sha512(ring::digest::Context::new(&ring::digest::SHA512)),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Md5(h) => h.update(data),
            Hasher::Sha1(h) => sha1::Digest::update(h, data),
            Hasher::Sha256(h) => sha2::Digest::update(h, data),
            Hasher::Sha512(h) => {
                h.update(data);
            }
        }
    }

    fn finish(self) -> Vec<u8> {
        match self {
            Hasher::Md5(h) => h.finalize().to_vec(),
            Hasher::Sha1(h) => sha1::Digest::finalize(h).to_vec(),
            Hasher::Sha256(h) => sha2::Digest::finalize(h).to_vec(),
            Hasher::Sha512(h) => h.finish().as_ref().to_vec(),
        }
    }
}

struct ComputeOutput {
    md5: String,
    sha1: String,
    sha256: String,
    sha512: String,
    seconds: f64,
}

enum ComputeError {
    Cancelled,
    Failed(String),
}

#[derive(Clone, Copy)]
struct SlotPtr(*mut u8);
// SAFETY: 读写槽位由 Barrier 同步，读线程只访问当前块，写线程只访问另一块。
unsafe impl Send for SlotPtr {}
unsafe impl Sync for SlotPtr {}

fn open_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2 | 0x4)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)
}

fn read_chunk(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

fn compute_hashes(
    path: &Path,
    size_hint: u64,
    shared: &Arc<Shared>,
    stream_buf: &mut Vec<u8>,
) -> Result<ComputeOutput, ComputeError> {
    let mut file = open_file(path).map_err(|e| ComputeError::Failed(e.to_string()))?;
    let file_size = file.metadata().map(|m| m.len()).unwrap_or(size_hint);
    let start = Instant::now();

    if file_size <= READ_ALL_LIMIT {
        let mut data: Vec<u8> = Vec::with_capacity(file_size as usize + 16);
        file.read_to_end(&mut data)
            .map_err(|e| ComputeError::Failed(e.to_string()))?;
        if shared.cancelled() {
            return Err(ComputeError::Cancelled);
        }
        let digests = if data.len() <= TINY_LIMIT {
            hash_sequential(&data)
        } else {
            hash_parallel_slice(&data)
        };
        return Ok(build_output(digests, start.elapsed().as_secs_f64()));
    }

    if shared.cancelled() {
        return Err(ComputeError::Cancelled);
    }
    if stream_buf.len() < 2 * CHUNK {
        *stream_buf = vec![0u8; 2 * CHUNK];
    }
    let digests = hash_streaming(file, file_size, shared, stream_buf, start)?;
    Ok(build_output(digests, start.elapsed().as_secs_f64()))
}

fn hash_sequential(data: &[u8]) -> [Vec<u8>; 4] {
    let mut out: [Vec<u8>; 4] = std::array::from_fn(|_| Vec::new());
    for (i, alg) in ALGS.iter().enumerate() {
        let mut h = Hasher::new(*alg);
        h.update(data);
        out[i] = h.finish();
    }
    out
}

fn hash_parallel_slice(data: &[u8]) -> [Vec<u8>; 4] {
    std::thread::scope(|scope| {
        let handles: Vec<_> = ALGS
            .iter()
            .enumerate()
            .map(|(i, alg)| {
                let alg = *alg;
                scope.spawn(move || {
                    let mut h = Hasher::new(alg);
                    h.update(data);
                    (i, h.finish())
                })
            })
            .collect();
        let mut out: [Vec<u8>; 4] = std::array::from_fn(|_| Vec::new());
        for handle in handles {
            if let Ok((i, digest)) = handle.join() {
                out[i] = digest;
            }
        }
        out
    })
}

/// 单线程顺序读文件（双缓冲），4 个哈希算法各占一个线程并行计算。
/// 每读入一块，读取线程立刻开始预读下一块，同时 4 个哈希线程并发处理当前块。
fn hash_streaming(
    mut file: File,
    file_size: u64,
    shared: &Arc<Shared>,
    stream_buf: &mut [u8],
    start: Instant,
) -> Result<[Vec<u8>; 4], ComputeError> {
    let bar_start = Barrier::new(5);
    let bar_done = Barrier::new(5);
    let slot_len = AtomicUsize::new(0);
    let buf_ptr = SlotPtr(stream_buf.as_mut_ptr());
    let total_size = file_size.max(1);
    let mut last_post = Instant::now();
    let mut completed: u64 = 0;
    let mut read_error: Option<String> = None;
    let mut cancelled = false;

    let digests: [Vec<u8>; 4] = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(4);
        for (i, alg) in ALGS.iter().enumerate() {
            let alg = *alg;
            let bs = &bar_start;
            let bd = &bar_done;
            let sl = &slot_len;
            let bp = buf_ptr;
            handles.push((
                i,
                scope.spawn(move || {
                    let bp = bp;
                    let mut hasher = Hasher::new(alg);
                    let mut cur = 0usize;
                    loop {
                        bs.wait();
                        let n = sl.load(Ordering::Acquire);
                        if n == 0 {
                            break;
                        }
                        // SAFETY: 当前槽位由读取线程写完后通过 Barrier 发布，其他线程不写入该槽位。
                        let slice = unsafe { std::slice::from_raw_parts(bp.0.add(cur * CHUNK), n) };
                        hasher.update(slice);
                        bd.wait();
                        cur ^= 1;
                    }
                    hasher.finish()
                }),
            ));
        }

        // 读取线程：先读第一块
        let mut cur = 0usize;
        let mut next = read_chunk(
            &mut file,
            unsafe { std::slice::from_raw_parts_mut(buf_ptr.0, CHUNK) },
        );
        loop {
            let n = match next {
                Ok(n) => n,
                Err(e) => {
                    if read_error.is_none() {
                        read_error = Some(e.to_string());
                    }
                    0
                }
            };
            slot_len.store(n, Ordering::Release);
            bar_start.wait();
            if n == 0 {
                break;
            }

            // 哈希线程处理当前块时，读取线程预读下一块到另一个槽位
            next = read_chunk(
                &mut file,
                unsafe {
                    std::slice::from_raw_parts_mut(buf_ptr.0.add((cur ^ 1) * CHUNK), CHUNK)
                },
            );
            bar_done.wait();
            completed += n as u64;

            if shared.cancelled() {
                cancelled = true;
                slot_len.store(0, Ordering::Release);
                bar_start.wait();
                break;
            }

            let now = Instant::now();
            if now.duration_since(last_post) >= Duration::from_millis(70) {
                last_post = now;
                let percent = (((completed as u128 * 100) / total_size as u128).min(99)) as i32;
                let elapsed = now.duration_since(start).as_secs_f64().max(1e-6);
                let mbps = completed as f64 / 1_048_576.0 / elapsed;
                shared.post_boxed(
                    WM_APP_PROGRESS,
                    MsgProgress {
                        percent,
                        mbps,
                    },
                );
            }
            cur ^= 1;
        }

        let mut out: [Vec<u8>; 4] = std::array::from_fn(|_| Vec::new());
        for (i, handle) in handles {
            if let Ok(digest) = handle.join() {
                out[i] = digest;
            }
        }
        out
    });

    if cancelled {
        return Err(ComputeError::Cancelled);
    }
    if let Some(err) = read_error {
        return Err(ComputeError::Failed(err));
    }
    if digests.iter().any(|d| d.is_empty()) {
        return Err(ComputeError::Failed("哈希线程异常退出".to_string()));
    }
    Ok(digests)
}

fn build_output(digests: [Vec<u8>; 4], seconds: f64) -> ComputeOutput {
    ComputeOutput {
        md5: hex(&digests[0]),
        sha1: hex(&digests[1]),
        sha256: hex(&digests[2]),
        sha512: hex(&digests[3]),
        seconds,
    }
}
