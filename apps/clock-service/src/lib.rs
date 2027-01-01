//! Shared timerfd helpers for `denial-clockd` and `denial-clock-wake`, and the
//! daemon's sound.

pub mod playback;

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use async_io::Async;

/// `TFD_TIMER_CANCEL_ON_SET` from `<sys/timerfd.h>` (not always exposed by `libc`).
const TFD_TIMER_CANCEL_ON_SET: libc::c_int = 1 << 1;
/// Far-future timestamp (~year 2200) for monitoring wall-clock jumps.
const FAR_FUTURE_SECS: libc::time_t = 7_258_118_400;

/// Creates an async non-blocking timerfd for `clock_id` (`CLOCK_REALTIME` or
/// `CLOCK_REALTIME_ALARM`).
pub fn create_timerfd(clock_id: libc::clockid_t) -> io::Result<Async<OwnedFd>> {
    // SAFETY: timerfd_create returns a new fd or -1 with errno set.
    let raw = unsafe { libc::timerfd_create(clock_id, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: raw is a newly created valid fd.
    let owned = unsafe { OwnedFd::from_raw_fd(raw) };
    Async::new(owned)
}

/// Arms `timer` to fire at absolute UTC `epoch_secs` (or disarms if `None`).
pub fn arm_abs_secs(timer: &Async<OwnedFd>, epoch_secs: Option<i64>) -> io::Result<()> {
    arm_abs_ns(timer, epoch_secs.map(|s| (s.max(1), 0)))
}

/// Arms `timer` to fire at absolute UTC `(secs, nanos)` (or disarms if `None`).
pub fn arm_abs_ns(timer: &Async<OwnedFd>, target: Option<(i64, i64)>) -> io::Result<()> {
    let spec = match target {
        Some((sec, nsec)) => libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: libc::timespec {
                tv_sec: sec.max(1) as libc::time_t,
                tv_nsec: nsec.clamp(0, 999_999_999) as libc::c_long,
            },
        },
        None => libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
        },
    };
    let flags = if target.is_some() {
        libc::TFD_TIMER_ABSTIME
    } else {
        0
    };
    // SAFETY: spec is valid and timer holds a valid timerfd.
    let ret =
        unsafe { libc::timerfd_settime(timer.as_raw_fd(), flags, &spec, std::ptr::null_mut()) };
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Creates and arms a `CLOCK_REALTIME` timerfd with `TFD_TIMER_CANCEL_ON_SET`
/// so any discontinuous wall-clock change (NTP, `rtc-offset`, `timedated`)
/// wakes the async loop immediately with `ECANCELED`.
pub fn create_clock_jump_watch() -> io::Result<Async<OwnedFd>> {
    let timer = create_timerfd(libc::CLOCK_REALTIME)?;
    rearm_clock_jump_watch(&timer)?;
    Ok(timer)
}

pub fn rearm_clock_jump_watch(timer: &Async<OwnedFd>) -> io::Result<()> {
    let spec = libc::itimerspec {
        it_interval: libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        },
        it_value: libc::timespec {
            tv_sec: FAR_FUTURE_SECS,
            tv_nsec: 0,
        },
    };
    // SAFETY: valid timerfd and itimerspec.
    let ret = unsafe {
        libc::timerfd_settime(
            timer.as_raw_fd(),
            libc::TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET,
            &spec,
            std::ptr::null_mut(),
        )
    };
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Drains expiration ticks from a readable timerfd. Returns `Ok(true)` if the
/// timer expired or was canceled (`ECANCELED`), `Ok(false)` on `EAGAIN`.
pub fn drain_timerfd(timer: &Async<OwnedFd>) -> io::Result<bool> {
    let mut expirations = 0u64;
    // SAFETY: expirations is an 8-byte aligned buffer on stack.
    let n = unsafe {
        libc::read(
            timer.as_raw_fd(),
            (&mut expirations as *mut u64).cast::<libc::c_void>(),
            std::mem::size_of::<u64>(),
        )
    };
    if n >= 0 {
        return Ok(true);
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::EAGAIN) => Ok(false),
        Some(libc::ECANCELED) => Ok(true),
        _ => Err(err),
    }
}

/// Waits until `timer` becomes readable and drains it.
pub async fn wait_timerfd(timer: &Async<OwnedFd>) -> io::Result<()> {
    loop {
        timer.readable().await?;
        if drain_timerfd(timer)? {
            return Ok(());
        }
    }
}
