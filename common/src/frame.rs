//! One animation frame at the next vertical blank of the window's monitor. Call `message` in the
//! window procedure, including for WM_NCDESTROY. Ask again only if the animation is still moving.
use std::{
    sync::Mutex,
    thread::{self, Thread},
    time::{Duration, Instant},
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    UI::WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer, WM_APP, WM_NCDESTROY, WM_TIMER},
};

// A window can be sliding and painting a hover at the same time.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Frame { Paint, Step }

const READY: u32 = WM_APP + 0x317;
const TIMER_BASE: usize = 0x4000_0000;
const IDLE: Duration = Duration::from_secs(3);

struct Request {
    window: isize,
    monitor: isize,
    frame: Frame,
    ticket: usize,
    posted: bool,
}

struct Worker {
    monitor: isize,
    thread: Thread,
    ticking: bool,
}

struct Queue {
    next: usize,
    pending: Vec<Request>,
    workers: Vec<Worker>,
}

impl Queue {
    const fn new() -> Self {
        Self { next: TIMER_BASE, pending: Vec::new(), workers: Vec::new() }
    }

    fn add(&mut self, window: isize, monitor: isize, frame: Frame) -> Option<usize> {
        if self.pending.iter().any(|r| r.window == window && r.frame == frame) {
            return None; // another paint must not postpone the pending frame
        }
        self.next = self.next.wrapping_add(1).max(TIMER_BASE);
        self.pending.push(Request { window, monitor, frame, ticket: self.next, posted: false });
        Some(self.next)
    }

    fn take(&mut self, window: isize, ticket: usize) -> Option<Frame> {
        let i = self.pending.iter().position(|r| r.window == window && r.ticket == ticket)?;
        Some(self.pending.swap_remove(i).frame)
    }

    fn waiting(&self, monitor: isize) -> bool {
        self.pending.iter().any(|r| r.monitor == monitor && !r.posted)
    }

    fn signal(&mut self, monitor: isize, mut post: impl FnMut(isize, usize)) {
        for r in &mut self.pending {
            if r.monitor == monitor && !r.posted {
                r.posted = true;
                post(r.window, r.ticket);
            }
        }
    }

    // Keep the ordinary 16 ms timer until the first pulse: cold DXGI enumeration can take
    // several refreshes. Once ticking, the timer is only a watchdog for a stalled driver.
    fn wake(&mut self, monitor: isize) -> u32 {
        if let Some(w) = self.workers.iter().find(|w| w.monitor == monitor) {
            w.thread.unpark();
            return if w.ticking { 100 } else { 16 };
        }
        if let Ok(worker) = thread::Builder::new().spawn(move || run(monitor)) {
            self.workers.push(Worker { monitor, thread: worker.thread().clone(), ticking: false });
        }
        16
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());

/// Request at most one outstanding frame of each kind, on the window's UI thread.
pub fn request(h: HWND, frame: Frame) {
    let monitor = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) } as isize;
    let mut q = QUEUE.lock().unwrap();
    let Some(ticket) = q.add(h as isize, monitor, frame) else { return };
    let timeout = q.wake(monitor);
    drop(q);
    unsafe { SetTimer(h, ticket, timeout, None) };
}

pub fn cancel(h: HWND, frame: Frame) {
    let mut q = QUEUE.lock().unwrap();
    if let Some(i) = q.pending.iter().position(|r| r.window == h as isize && r.frame == frame) {
        let ticket = q.pending.swap_remove(i).ticket;
        drop(q);
        unsafe { KillTimer(h, ticket) };
    }
}

/// Whichever arrives first wins. A late post or WM_TIMER, even to a recycled HWND, has the old ticket.
pub fn message(h: HWND, msg: u32, ticket: usize) -> Option<Frame> {
    if msg == WM_NCDESTROY {
        QUEUE.lock().unwrap().pending.retain(|r| r.window != h as isize);
    }
    if !matches!(msg, READY | WM_TIMER) || ticket < TIMER_BASE {
        return None;
    }
    let frame = QUEUE.lock().unwrap().take(h as isize, ticket)?;
    unsafe { KillTimer(h, ticket) };
    Some(frame)
}

fn output(monitor: isize) -> Option<(IDXGIFactory1, IDXGIOutput)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for a in 0.. {
            let adapter = factory.EnumAdapters1(a).ok()?;
            for i in 0.. {
                let Ok(out) = adapter.EnumOutputs(i) else { break };
                if out.GetDesc().is_ok_and(|d| d.AttachedToDesktop.as_bool() && d.Monitor.0 as isize == monitor) {
                    return Some((factory, out));
                }
            }
        }
        None
    }
}

// Never hold the lock during DXGI calls or wait on the UI thread. A slow paint can't accumulate
// ticks: after posting, the worker parks until a window asks for another frame.
fn run(monitor: isize) {
    let mut display = output(monitor);
    let mut last = None;
    loop {
        let mut q = QUEUE.lock().unwrap();
        if !q.waiting(monitor) {
            let idle = last.map_or(IDLE, |t: Instant| t.elapsed());
            if idle >= IDLE {
                q.workers.retain(|w| w.monitor != monitor);
                return;
            }
            drop(q);
            thread::park_timeout(IDLE - idle);
            continue;
        }
        drop(q);
        if display.as_ref().is_some_and(|(factory, _)| !unsafe { factory.IsCurrent() }.as_bool()) {
            display = output(monitor);
        }
        let synced = display.as_ref().is_some_and(|(_, out)| unsafe { out.WaitForVBlank() }.is_ok());
        if !synced || last.is_some_and(|t| t.elapsed() < Duration::from_millis(1)) {
            // Remote sessions can have no matching output. Some drivers return immediately when occluded.
            thread::sleep(Duration::from_millis(16));
        }
        let mut q = QUEUE.lock().unwrap();
        if last.is_none() {
            // Only this thread can retire its entry.
            q.workers.iter_mut().find(|w| w.monitor == monitor).unwrap().ticking = true;
        }
        last = Some(Instant::now());
        q.signal(monitor, |w, ticket| {
            unsafe { PostMessageW(w as HWND, READY, ticket, 0) };
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_paints_coalesce_without_stopping_a_slide_or_another_monitor() {
        let mut q = Queue::new();
        let paint = q.add(1, 10, Frame::Paint).unwrap();
        let slide = q.add(1, 10, Frame::Step).unwrap();
        let other = q.add(2, 20, Frame::Paint).unwrap();
        let mut posts = Vec::new();
        q.signal(10, |w, t| posts.push((w, t)));
        assert!(!q.waiting(10));
        assert!(q.waiting(20));
        assert_eq!(q.take(1, slide), Some(Frame::Step));
        assert_eq!(q.add(1, 10, Frame::Paint), None);
        let next = q.add(1, 10, Frame::Step).unwrap();
        q.signal(10, |w, t| posts.push((w, t)));
        q.signal(20, |w, t| posts.push((w, t)));
        assert_eq!(posts, [(1, paint), (1, slide), (1, next), (2, other)]);
        assert_eq!(q.take(1, paint), Some(Frame::Paint));
        assert_eq!(q.take(2, other), Some(Frame::Paint));
        assert!(!q.waiting(20));
    }

    #[test]
    fn late_wakeup_cannot_consume_a_new_frame_after_a_move() {
        let mut q = Queue::new();
        let old = q.add(1, 10, Frame::Step).unwrap();
        assert_eq!(q.take(1, old), Some(Frame::Step)); // watchdog won
        let new = q.add(1, 20, Frame::Step).unwrap();
        assert_eq!(q.take(1, old), None);
        assert!(!q.waiting(10));
        assert!(q.waiting(20));
        assert_eq!(q.take(1, new), Some(Frame::Step));
    }
}
