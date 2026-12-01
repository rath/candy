//! Owned, cancellable FFmpeg children. Neither their output nor diagnostics use the tty.
use anyhow::{Context, Result, ensure};
use std::{
    io::{self, Read},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, ChildStderr, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Process {
    child: Child,
    stdout: ChildStdout,
    stderr: ChildStderr,
    diagnostic: Vec<u8>,
    reaped: bool,
}

pub(super) enum ReadResult {
    Data(usize),
    Pending,
    End,
}

fn nonblocking(fd: &impl AsRawFd) -> io::Result<()> {
    // SAFETY: fcntl borrows a live pipe descriptor and changes only its flags.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags == -1 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == -1
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

impl Process {
    pub fn spawn(command: &mut Command) -> Result<Self> {
        let program = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .with_context(|| format!("Cannot start {program}; install FFmpeg (brew install ffmpeg) and put ffmpeg and ffprobe on PATH"))?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let process = Self {
            child,
            stdout,
            stderr,
            diagnostic: Vec::new(),
            reaped: false,
        };
        nonblocking(&process.stdout)?;
        nonblocking(&process.stderr)?;
        Ok(process)
    }

    pub fn wait_readable(&self, timeout: Duration) -> Result<()> {
        let mut descriptor = libc::pollfd {
            fd: self.stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let milliseconds = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: poll borrows one initialized descriptor owned by this child.
        if unsafe { libc::poll(&mut descriptor, 1, milliseconds) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error).context("Cannot wait for FFmpeg output");
            }
        }
        Ok(())
    }

    pub fn read(&mut self, output: &mut [u8]) -> Result<ReadResult> {
        let mut errors = [0; 2048];
        // Drain even after reaching the diagnostic limit, so stderr cannot deadlock decoding.
        for _ in 0..8 {
            match self.stderr.read(&mut errors) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let keep = n.min(8192usize.saturating_sub(self.diagnostic.len()));
                    self.diagnostic.extend_from_slice(&errors[..keep]);
                }
            }
        }
        match self.stdout.read(output) {
            Ok(0) => match self.child.try_wait()? {
                None => Ok(ReadResult::Pending),
                Some(status) => {
                    self.reaped = true;
                    ensure!(
                        status.success(),
                        "FFmpeg failed: {}",
                        String::from_utf8_lossy(&self.diagnostic).trim()
                    );
                    Ok(ReadResult::End)
                }
            },
            Ok(n) => Ok(ReadResult::Data(n)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(ReadResult::Pending)
            }
            Err(error) => Err(error).context("Cannot read FFmpeg output"),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.reaped {
            // SAFETY: this is the process group created for our still-owned child.
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(super) fn capture(command: &mut Command, limit: usize, cancel: &AtomicBool) -> Result<Vec<u8>> {
    ensure!(!cancel.load(Ordering::Acquire), "Media loading canceled");
    let mut process = Process::spawn(command)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut output = Vec::new();
    let mut buffer = [0; 16384];
    loop {
        ensure!(!cancel.load(Ordering::Acquire), "Media loading canceled");
        ensure!(
            Instant::now() < deadline,
            "FFmpeg timed out reading this file"
        );
        match process.read(&mut buffer)? {
            ReadResult::Data(n) => {
                ensure!(
                    output.len() + n <= limit,
                    "FFmpeg output exceeds the preview limit"
                );
                output.extend_from_slice(&buffer[..n]);
            }
            ReadResult::End => return Ok(output),
            ReadResult::Pending => thread::sleep(Duration::from_millis(5)),
        }
    }
}

pub(super) fn checked_frame_size(width: u32, height: u32) -> Result<usize> {
    candy_core::validate_dimensions(width, height).context("Invalid video frame dimensions")?;
    usize::try_from(u64::from(width) * u64::from(height) * 3).context("Video frame is too large")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_frame_allocations_keep_the_shared_pixel_limit() {
        assert_eq!(checked_frame_size(1600, 1200).unwrap(), 5_760_000);
        assert_eq!(checked_frame_size(3840, 2160).unwrap(), 24_883_200);
        assert!(checked_frame_size(0, 1200).is_err());
        assert!(checked_frame_size(1600, 0).is_err());
        assert!(checked_frame_size(10_000, 10_000).is_err());
        assert!(checked_frame_size(u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn capture_is_bounded_and_canceling_reaps_the_child() {
        let active = AtomicBool::new(false);
        assert!(capture(Command::new("/usr/bin/printf").arg("123456"), 3, &active).is_err());
        let stopped = Instant::now();
        assert!(
            capture(
                Command::new("/bin/sleep").arg("30"),
                3,
                &AtomicBool::new(true)
            )
            .is_err()
        );
        assert!(stopped.elapsed() < Duration::from_secs(1));
        let child = Process::spawn(Command::new("/bin/sleep").arg("30")).unwrap();
        let pid = child.child.id() as i32;
        drop(child);
        // SAFETY: signal zero only queries whether the PID is alive.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    }
}
