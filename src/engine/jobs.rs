//! Job Control & Background Process Group Table (`src/engine/jobs.rs`)

use crate::os::{ProcessManager, WaitOutcome};
use std::thread::JoinHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Running,
    Stopped,
    Done(i32),
}

impl JobStatus {
    pub fn label(&self) -> String {
        match self {
            JobStatus::Running => "Running".to_string(),
            JobStatus::Stopped => "Stopped".to_string(),
            JobStatus::Done(0) => "Done".to_string(),
            JobStatus::Done(code) => format!("Exit {}", code),
        }
    }
}

pub struct Job {
    pub id: usize,
    /// Process group ID (0 when job consists solely of built-in worker threads).
    pub pgid: u32,
    /// Lead or external child PIDs belonging to this job.
    pub pids: Vec<u32>,
    pub command: String,
    pub status: JobStatus,
    pub worker_threads: Vec<JoinHandle<i32>>,
}

#[derive(Default)]
pub struct JobTable {
    jobs: Vec<Job>,
    next_id: usize,
}

impl JobTable {
    pub fn new() -> Self {
        Self {
            jobs: Vec::new(),
            next_id: 1,
        }
    }

    pub fn add_job(
        &mut self,
        pgid: u32,
        pids: Vec<u32>,
        command: String,
        status: JobStatus,
        worker_threads: Vec<JoinHandle<i32>>,
    ) -> usize {
        if self.next_id == 0 {
            self.next_id = 1;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.jobs.push(Job {
            id,
            pgid,
            pids,
            command,
            status,
            worker_threads,
        });
        id
    }

    /// Polls background OS processes & worker threads, reaping completed jobs
    /// and returning human-readable status transitions.
    pub fn poll_and_reap(&mut self, pm: &dyn ProcessManager) -> Vec<String> {
        let mut notifications = Vec::new();

        for job in &mut self.jobs {
            if matches!(job.status, JobStatus::Done(_)) {
                continue;
            }

            if !job.pids.is_empty() {
                let mut all_exited = true;
                let mut last_code = 0;
                let mut any_stopped = false;

                for &pid in &job.pids {
                    match pm.try_wait_pid(pid) {
                        Ok(WaitOutcome::Exited(code)) => {
                            last_code = code;
                        }
                        Ok(WaitOutcome::Signaled(code)) => {
                            last_code = code;
                        }
                        Ok(WaitOutcome::Stopped(_)) => {
                            any_stopped = true;
                            all_exited = false;
                        }
                        Ok(WaitOutcome::StillRunning) | Err(_) => {
                            all_exited = false;
                        }
                    }
                }

                if any_stopped && job.status != JobStatus::Stopped {
                    job.status = JobStatus::Stopped;
                    notifications.push(format!("[{}] Stopped\t{}", job.id, job.command));
                } else if all_exited {
                    // Join any companion builtin threads in this pipeline
                    for handle in job.worker_threads.drain(..) {
                        let _ = handle.join();
                    }
                    job.status = JobStatus::Done(last_code);
                    notifications.push(format!(
                        "[{}] {}\t{}",
                        job.id,
                        job.status.label(),
                        job.command
                    ));
                }
            } else if !job.worker_threads.is_empty()
                && job.worker_threads.iter().all(|h| h.is_finished())
            {
                let mut code = 0;
                for handle in job.worker_threads.drain(..) {
                    if let Ok(c) = handle.join() {
                        code = c;
                    }
                }
                job.status = JobStatus::Done(code);
                notifications.push(format!(
                    "[{}] {}\t{}",
                    job.id,
                    job.status.label(),
                    job.command
                ));
            }
        }

        // Remove already-reported Done jobs
        self.jobs.retain(|j| !matches!(j.status, JobStatus::Done(_)));
        if self.jobs.is_empty() {
            self.next_id = 1;
        }

        notifications
    }

    pub fn active_jobs(&self) -> &[Job] {
        &self.jobs
    }

    pub fn find_job_mut(&mut self, id: Option<usize>) -> Option<&mut Job> {
        match id {
            Some(target) => self.jobs.iter_mut().find(|j| j.id == target),
            None => self
                .jobs
                .iter_mut()
                .rev()
                .find(|j| matches!(j.status, JobStatus::Stopped | JobStatus::Running)),
        }
    }

    pub fn remove_job(&mut self, id: usize) -> Option<Job> {
        let pos = self.jobs.iter().position(|j| j.id == id)?;
        let removed = self.jobs.remove(pos);
        if self.jobs.is_empty() {
            self.next_id = 1;
        }
        Some(removed)
    }

    pub fn format_table(&self) -> String {
        if self.jobs.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        for job in &self.jobs {
            let pid_display = if job.pgid > 0 {
                job.pgid
            } else {
                job.pids.first().copied().unwrap_or(0)
            };
            out.push_str(&format!(
                "[{}] {:<10} (pgid {:>6})  {}\n",
                job.id,
                job.status.label(),
                pid_display,
                job.command
            ));
        }
        out
    }
}
