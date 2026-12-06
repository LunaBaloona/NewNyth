//! Calls to the nythd daemon, on their own background thread.
//!
//! Each call is a session D-Bus round trip with a 500 ms timeout. Made on
//! the UI thread, a slow or missing bus stalled the window for that long
//! on every auto-switch save and on the calibration wizard's Start. The
//! window now hands each [`Call`] to a [`DaemonLink`] and picks the
//! [`Reply`] up on a later frame, the same way it talks to the mouse
//! through [`crate::device::Worker`].
//!
//! The daemon has its own thread rather than a slot on the device worker:
//! every device job opens the mouse first, and these calls must work with
//! the mouse unplugged.

use std::sync::mpsc;

/// A request for the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    /// A config file was saved: ask the daemon to reload it now rather
    /// than on its next file poll.
    ConfigChanged,
    /// Is the daemon on the bus?
    IsRunning,
    /// Does the running daemon apply the profile lock?
    LockSupport,
}

/// The answer to a [`Call`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    ConfigChanged(Result<(), String>),
    IsRunning(bool),
    /// What to tell the user about a lock just set, if anything.
    LockWarning(Option<&'static str>),
}

/// The real daemon, over the session bus.
pub fn session_bus(call: Call) -> Reply {
    use roccat_nyth_profile::daemon_client;
    match call {
        Call::ConfigChanged => Reply::ConfigChanged(daemon_client::notify_config_changed()),
        Call::IsRunning => Reply::IsRunning(daemon_client::daemon_running()),
        Call::LockSupport => Reply::LockWarning(daemon_client::lock_warning()),
    }
}

/// The background thread and its two channels. `C` is the caller's tag,
/// handed back with each reply.
pub struct DaemonLink<C> {
    calls: mpsc::Sender<(Call, C)>,
    replies: mpsc::Receiver<(C, Reply)>,
    in_flight: usize,
}

impl<C: Send + 'static> DaemonLink<C> {
    /// Start the thread. `backend` answers each call (in order) and `wake`
    /// runs after every reply so the window repaints and collects it.
    pub fn spawn<B, W>(backend: B, wake: W) -> Self
    where
        B: Fn(Call) -> Reply + Send + 'static,
        W: Fn() + Send + 'static,
    {
        let (call_tx, call_rx) = mpsc::channel::<(Call, C)>();
        let (reply_tx, reply_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("newnyth-daemon".into())
            .spawn(move || {
                // Ends when the window drops its link (sender closed).
                for (call, tag) in call_rx {
                    if reply_tx.send((tag, backend(call))).is_err() {
                        break;
                    }
                    wake();
                }
            })
            .expect("could not start the daemon thread");
        Self {
            calls: call_tx,
            replies: reply_rx,
            in_flight: 0,
        }
    }

    /// Queue a call behind any already submitted.
    pub fn submit(&mut self, call: Call, tag: C) {
        if self.calls.send((call, tag)).is_ok() {
            self.in_flight += 1;
        } else {
            log::error!("Daemon thread is gone; call dropped");
        }
    }

    /// The next reply, if any (never blocks).
    pub fn try_recv(&mut self) -> Option<(C, Reply)> {
        let next = self.replies.try_recv().ok();
        if next.is_some() {
            self.in_flight -= 1;
        }
        next
    }

    /// Calls submitted but not yet collected.
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// Wait (bounded) for the next reply.
    fn recv<C: Send + 'static>(link: &mut DaemonLink<C>) -> (C, Reply) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(r) = link.try_recv() {
                return r;
            }
            assert!(Instant::now() < deadline, "no reply within 5 s");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn replies_come_back_in_order_with_their_tags() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let mut link = DaemonLink::spawn(
            move |call| {
                log.lock().unwrap().push(call);
                match call {
                    Call::ConfigChanged => Reply::ConfigChanged(Err("no bus".into())),
                    Call::IsRunning => Reply::IsRunning(true),
                    Call::LockSupport => Reply::LockWarning(None),
                }
            },
            || {},
        );
        link.submit(Call::IsRunning, 1);
        link.submit(Call::ConfigChanged, 2);
        assert_eq!(link.in_flight(), 2);
        assert_eq!(recv(&mut link), (1, Reply::IsRunning(true)));
        assert_eq!(
            recv(&mut link),
            (2, Reply::ConfigChanged(Err("no bus".into())))
        );
        assert_eq!(link.in_flight(), 0);
        assert_eq!(
            *seen.lock().unwrap(),
            [Call::IsRunning, Call::ConfigChanged]
        );
    }

    #[test]
    fn submit_returns_before_the_call_finishes() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let mut link = DaemonLink::spawn(
            move |_| {
                release_rx.lock().unwrap().recv().unwrap();
                Reply::IsRunning(false)
            },
            || {},
        );
        link.submit(Call::IsRunning, ());
        // The backend is still blocked, so nothing can have come back.
        assert!(link.try_recv().is_none());
        assert_eq!(link.in_flight(), 1);
        release_tx.send(()).unwrap();
        assert_eq!(recv(&mut link), ((), Reply::IsRunning(false)));
    }

    #[test]
    fn wake_runs_after_each_reply() {
        let wakes = Arc::new(Mutex::new(0));
        let count = Arc::clone(&wakes);
        let mut link = DaemonLink::spawn(
            |_| Reply::IsRunning(true),
            move || *count.lock().unwrap() += 1,
        );
        link.submit(Call::IsRunning, ());
        link.submit(Call::IsRunning, ());
        recv(&mut link);
        recv(&mut link);
        // The second wake may land just after its reply is collected.
        let deadline = Instant::now() + Duration::from_secs(5);
        while *wakes.lock().unwrap() < 2 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
