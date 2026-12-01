//! In-memory `Host` used by unit tests. Not compiled into the binary.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{bail, Result};
use async_trait::async_trait;

use crate::host::{CmdOutput, Host};

#[derive(Default)]
pub struct FakeHost {
    files: Mutex<HashMap<PathBuf, Vec<u8>>>,
    dirs: Mutex<HashSet<PathBuf>>,
    commands: Mutex<Vec<(String, Vec<String>)>>,
    outputs: Mutex<HashMap<String, CmdOutput>>,
    queues: Mutex<HashMap<String, VecDeque<CmdOutput>>>,
    /// Program names whose next `run` calls fail outright (exec error).
    run_errors: Mutex<HashMap<String, VecDeque<String>>>,
    download: Mutex<Vec<u8>>,
    hash: Mutex<String>,
    connects: Mutex<Vec<SocketAddr>>,
    /// One address whose `connect` fails; every other address still succeeds.
    unreachable: Mutex<Option<SocketAddr>>,
    /// Where the next N connects must fail before the address comes up.
    coming_up: Mutex<HashMap<SocketAddr, usize>>,
}

impl FakeHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put_file(&self, path: &Path, bytes: Vec<u8>) {
        self.files
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), bytes);
    }

    pub fn set_download(&self, bytes: Vec<u8>) {
        *self.download.lock().unwrap() = bytes;
    }

    pub fn set_hash(&self, hash: &str) {
        *self.hash.lock().unwrap() = hash.to_string();
    }

    /// Make `connect` to exactly this address fail; the liveness probe's
    /// egress leg can then fail while its local-listener leg succeeds.
    pub fn set_unreachable(&self, addr: SocketAddr) {
        *self.unreachable.lock().unwrap() = Some(addr);
    }

    /// Fail the next `times` connects to `addr`, then let it answer: models a
    /// listener that binds a few seconds after the unit reports active.
    pub fn fail_connects(&self, addr: SocketAddr, times: usize) {
        self.coming_up.lock().unwrap().insert(addr, times);
    }

    pub fn set_command_output(&self, program: &str, status: i32, stdout: &str, stderr: &str) {
        self.outputs.lock().unwrap().insert(
            program.to_string(),
            CmdOutput {
                status: Some(status),
                stdout: stdout.to_string(),
                stderr: stderr.to_string(),
            },
        );
    }

    /// Responses consumed in order for `program`; falls back to
    /// `set_command_output` once the queue is empty.
    pub fn queue_command_outputs(&self, program: &str, outputs: &[(i32, &str, &str)]) {
        let mut queues = self.queues.lock().unwrap();
        let queue = queues.entry(program.to_string()).or_default();
        for (status, stdout, stderr) in outputs {
            queue.push_back(CmdOutput {
                status: Some(*status),
                stdout: (*stdout).to_string(),
                stderr: (*stderr).to_string(),
            });
        }
    }

    pub fn commands(&self) -> Vec<(String, Vec<String>)> {
        self.commands.lock().unwrap().clone()
    }

    /// Make the next `run` calls for `program` fail like an exec error would
    /// (the file exists but cannot be executed), instead of returning output.
    pub fn queue_run_errors(&self, program: &str, messages: &[&str]) {
        let mut errors = self.run_errors.lock().unwrap();
        let queue = errors.entry(program.to_string()).or_default();
        for message in messages {
            queue.push_back((*message).to_string());
        }
    }

    pub fn dir_exists(&self, path: &Path) -> bool {
        self.dirs.lock().unwrap().contains(path)
    }

    pub fn file(&self, path: &Path) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path).cloned()
    }
}

#[async_trait]
impl Host for FakeHost {
    async fn run(&self, program: &str, args: &[String]) -> Result<CmdOutput> {
        self.commands
            .lock()
            .unwrap()
            .push((program.to_string(), args.to_vec()));
        // `install -m MODE SRC DST` moves bytes on the real host; model that so
        // a following `rename(dst, …)` has something to find.
        if program == "install" && args.len() >= 4 {
            let bytes = self
                .files
                .lock()
                .unwrap()
                .get(Path::new(&args[2]))
                .cloned();
            if let Some(bytes) = bytes {
                self.files
                    .lock()
                    .unwrap()
                    .insert(PathBuf::from(&args[3]), bytes);
            }
        }
        let run_error = {
            let mut errors = self.run_errors.lock().unwrap();
            errors.get_mut(program).and_then(|q| q.pop_front())
        };
        if let Some(message) = run_error {
            return Err(anyhow::anyhow!(message));
        }
        let queued = {
            let mut queues = self.queues.lock().unwrap();
            queues.get_mut(program).and_then(|q| q.pop_front())
        };
        if let Some(output) = queued {
            return Ok(output);
        }
        Ok(self
            .outputs
            .lock()
            .unwrap()
            .get(program)
            .cloned()
            .unwrap_or(CmdOutput {
                status: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }))
    }

    async fn read(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        Ok(self.files.lock().unwrap().get(path).cloned())
    }

    async fn write(&self, path: &Path, bytes: &[u8], _mode: u32) -> Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), bytes.to_vec());
        Ok(())
    }

    async fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        let bytes = self.files.lock().unwrap().remove(from);
        match bytes {
            Some(bytes) => {
                self.files
                    .lock()
                    .unwrap()
                    .insert(to.to_path_buf(), bytes);
                Ok(())
            }
            None => bail!("rename: {} does not exist", from.display()),
        }
    }

    async fn remove(&self, path: &Path) -> Result<()> {
        self.files.lock().unwrap().remove(path);
        Ok(())
    }

    async fn remove_dir_all(&self, path: &Path) -> Result<()> {
        self.files
            .lock()
            .unwrap()
            .retain(|file, _| !file.starts_with(path));
        self.dirs.lock().unwrap().retain(|dir| !dir.starts_with(path));
        Ok(())
    }

    async fn create_dir_all(&self, path: &Path) -> Result<()> {
        self.dirs.lock().unwrap().insert(path.to_path_buf());
        Ok(())
    }

    async fn is_file(&self, path: &Path) -> Result<bool> {
        Ok(self.files.lock().unwrap().contains_key(path))
    }

    async fn canonicalize(&self, path: &Path) -> Result<PathBuf> {
        let exists = self.dirs.lock().unwrap().contains(path)
            || self.files.lock().unwrap().contains_key(path);
        if exists {
            Ok(path.to_path_buf())
        } else {
            bail!("canonicalize: {} does not exist", path.display())
        }
    }

    async fn connect(&self, addr: SocketAddr, _timeout: Duration) -> Result<()> {
        self.connects.lock().unwrap().push(addr);
        if self.unreachable.lock().unwrap().as_ref() == Some(&addr) {
            bail!("connection refused");
        }
        let mut coming_up = self.coming_up.lock().unwrap();
        if let Some(remaining) = coming_up.get_mut(&addr) {
            if *remaining > 0 {
                *remaining -= 1;
                bail!("connection refused");
            }
        }
        drop(coming_up);
        Ok(())
    }

    async fn download(&self, _url: &str, dest: &Path) -> Result<()> {
        let bytes = self.download.lock().unwrap().clone();
        self.files
            .lock()
            .unwrap()
            .insert(dest.to_path_buf(), bytes);
        Ok(())
    }

    async fn sha256_file(&self, path: &Path) -> Result<String> {
        if !self.files.lock().unwrap().contains_key(path) {
            bail!("sha256: {} does not exist", path.display());
        }
        Ok(self.hash.lock().unwrap().clone())
    }
}
