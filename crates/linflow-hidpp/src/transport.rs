// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Report transport: hidraw on Linux, plus an in-memory mock for tests.
//!
//! Writes are crate-private: `Transport` methods require a [`CrateOnly`] token that only this
//! crate can construct. Outside code can open a `Hidraw` and hand it to `Device`, but can never
//! write bytes to it directly, so every report goes through `call::build_request` and its
//! allow-list (spec §7.0).

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use zeroize::Zeroize;

/// Capability token: constructible only inside this crate.
#[derive(Debug, Clone, Copy)]
pub struct CrateOnly(());

impl CrateOnly {
    pub(crate) const fn new() -> Self {
        Self(())
    }
}

pub trait Transport: Send {
    #[doc(hidden)]
    fn write_report(&mut self, token: CrateOnly, report: &[u8]) -> io::Result<()>;
    /// Read one report, waiting at most `timeout`. `Ok(None)` on timeout.
    #[doc(hidden)]
    fn read_report(&mut self, token: CrateOnly, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
    /// Discard reports already queued (late replies to calls that timed out), so they cannot
    /// be taken for the answer to the next request. Default: nothing queued to discard.
    #[doc(hidden)]
    fn drain(&mut self, _token: CrateOnly) -> io::Result<usize> {
        Ok(0)
    }
}

/// A `/dev/hidrawN` node.
#[derive(Debug)]
pub struct Hidraw {
    path: PathBuf,
    file: File,
}

impl Hidraw {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self {
            path: path.to_owned(),
            file,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Transport for Hidraw {
    fn write_report(&mut self, _: CrateOnly, report: &[u8]) -> io::Result<()> {
        self.file.write_all(report)
    }

    fn read_report(&mut self, _: CrateOnly, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        use rustix::event::{PollFd, PollFlags, poll};
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let fd = self.file.as_fd();
            let mut fds = [PollFd::new(&fd, PollFlags::IN)];
            let ts = rustix::event::Timespec::try_from(left).map_err(io::Error::other)?;
            match poll(&mut fds, Some(&ts)) {
                Ok(0) => return Ok(None),
                Ok(_) => {
                    let mut buf = [0u8; 64];
                    let n = self.file.read(&mut buf)?;
                    let out = buf[..n].to_vec();
                    buf.zeroize(); // may hold identifier bytes (0x0021 replies)
                    return Ok(Some(out));
                }
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn drain(&mut self, _: CrateOnly) -> io::Result<usize> {
        use rustix::event::{PollFd, PollFlags, poll};
        let zero = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let mut n = 0;
        // Bounded: a device streaming notifications must not keep us here.
        while n < 64 {
            let fd = self.file.as_fd();
            let mut fds = [PollFd::new(&fd, PollFlags::IN)];
            match poll(&mut fds, Some(&zero)) {
                Ok(0) => break,
                Ok(_) => {
                    let mut buf = [0u8; 64];
                    let _ = self.file.read(&mut buf)?;
                    buf.zeroize(); // may hold identifier bytes (0x0021 replies)
                    n += 1;
                }
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(n)
    }
}

/// Scripted transport for tests: records writes, replays queued inbound reports.
#[derive(Debug, Default)]
pub struct MockTransport {
    pub written: Vec<Vec<u8>>,
    pub inbound: VecDeque<Vec<u8>>,
    /// Called on each write to queue replies.
    pub responder: Option<Responder>,
}

/// Mock reply generator: request bytes → inbound reports to queue.
pub type Responder = fn(&[u8]) -> Vec<Vec<u8>>;

impl Transport for MockTransport {
    fn write_report(&mut self, _: CrateOnly, report: &[u8]) -> io::Result<()> {
        self.written.push(report.to_vec());
        if let Some(f) = self.responder {
            self.inbound.extend(f(report));
        }
        Ok(())
    }

    fn read_report(&mut self, _: CrateOnly, _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        Ok(self.inbound.pop_front())
    }
}
