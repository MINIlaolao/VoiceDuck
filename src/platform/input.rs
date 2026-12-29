//! The hook lives on a dedicated message thread. Only trigger transitions
//! and a one-bit chord signal cross to the audio thread.
use std::{
    io,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use voiceduck_core::Input;
use windows::{
    Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::{
            Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler},
            LibraryLoader::GetModuleHandleW,
            Threading::GetCurrentThreadId,
        },
        UI::{
            Input::KeyboardAndMouse::GetAsyncKeyState,
            WindowsAndMessaging::{
                CallNextHookEx, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, MSG,
                PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
                UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_QUIT,
            },
        },
    },
    core::BOOL,
};

static STOP: AtomicBool = AtomicBool::new(false);
static KEY: AtomicU32 = AtomicU32::new(0);
static DOWN: AtomicBool = AtomicBool::new(false);
static CHORD: AtomicBool = AtomicBool::new(false);
static SENDER: OnceLock<Sender<Input>> = OnceLock::new();

unsafe extern "system" fn console(event: u32) -> BOOL {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        STOP.store(true, Ordering::Release);
        return BOOL(1);
    }
    BOOL(0)
}

fn other_key_held(key: u32) -> bool {
    // Skip the three aggregate modifier aliases. Side-specific codes are sampled.
    (8..=254).any(|k| {
        k != key && !(0x10..=0x12).contains(&k) && unsafe { GetAsyncKeyState(k as i32) } < 0
    })
}

fn transition(key: u32, up: bool) -> Option<Input> {
    let trigger = KEY.load(Ordering::Relaxed);
    if key == trigger {
        if DOWN.swap(!up, Ordering::AcqRel) == up {
            if up {
                return Some(Input::Up);
            }
            let chord = other_key_held(trigger);
            CHORD.store(chord, Ordering::Relaxed);
            return Some(Input::Down { chord });
        }
    } else if !up && DOWN.load(Ordering::Acquire) && !CHORD.swap(true, Ordering::Relaxed) {
        return Some(Input::Chord);
    }
    None
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == 0 {
        let event = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        if !event.flags.contains(LLKHF_INJECTED)
            && let Some(input) = transition(event.vkCode, event.flags.contains(LLKHF_UP))
            && let Some(sender) = SENDER.get()
        {
            let _ = sender.send(input);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

pub struct Listener {
    events: Receiver<Input>,
    thread_id: u32,
    worker: Option<JoinHandle<()>>,
}
impl Listener {
    pub fn start(key: u32) -> io::Result<Self> {
        let (tx, events) = mpsc::channel();
        SENDER
            .set(tx)
            .map_err(|_| io::Error::other("hook already active"))?;
        KEY.store(key, Ordering::Release);
        unsafe { SetConsoleCtrlHandler(Some(console), true) }.map_err(io::Error::other)?;
        let (ready, rx) = mpsc::channel();
        let worker = thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let result = GetModuleHandleW(None).and_then(|module| {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), Some(module.into()), 0)
            });
            let handle = match result {
                Ok(handle) => handle,
                Err(e) => {
                    let _ = ready.send(Err(io::Error::other(e)));
                    return;
                }
            };
            let _ = ready.send(Ok(GetCurrentThreadId()));
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
            let _ = UnhookWindowsHookEx(handle);
            STOP.store(true, Ordering::Release);
        });
        let thread_id = rx.recv().map_err(io::Error::other)??;
        Ok(Self {
            events,
            thread_id,
            worker: Some(worker),
        })
    }
    pub fn stopped(&self) -> bool {
        STOP.load(Ordering::Acquire)
    }

    pub fn next(&self, timeout: Duration) -> Input {
        if let Ok(event) = self.events.recv_timeout(timeout) {
            return event;
        }
        // If a desktop change lost the key-up callback, fail toward release.
        let key = KEY.load(Ordering::Acquire);
        if DOWN.load(Ordering::Acquire)
            && unsafe { GetAsyncKeyState(key as i32) } >= 0
            && DOWN.swap(false, Ordering::AcqRel)
        {
            return Input::Up;
        }
        Input::Tick
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        unsafe {
            let _ = SetConsoleCtrlHandler(Some(console), false);
            if PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)).is_ok()
                && let Some(worker) = self.worker.take()
            {
                let _ = worker.join();
            }
        }
    }
}
