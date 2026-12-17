//! Streaming Built-in Structured English Commands (`src/engine/builtins.rs`)
//!
//! All pipeline-capable English built-ins operate directly on `Read` and `Write`
//! stream handles (backed by OS pipes `os_pipe::PipeReader` / `PipeWriter` or files/TTY)
//! so arbitrarily large files and streams flow line-by-line with bounded RAM.

use crate::engine::expand::expand_glob;
use crate::grammar::ast::CountMode;
use regex::RegexBuilder;
use std::collections::{HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use walkdir::WalkDir;

/// Thread-safe, pre-evaluated English built-in ready to run inside an OS pipe thread.
#[derive(Debug, Clone)]
pub enum PreparedBuiltin {
    Show {
        output: String,
    },
    FindText {
        pattern: String,
        source: Option<PathBuf>,
        ignore_case: bool,
    },
    SortLines {
        reverse: bool,
        unique: bool,
    },
    UniqueLines,
    Count {
        mode: CountMode,
        source: Option<PathBuf>,
    },
    ReadFile {
        path: PathBuf,
    },
    FirstLines {
        count: usize,
        source: Option<PathBuf>,
    },
    LastLines {
        count: usize,
        source: Option<PathBuf>,
    },
    ReplaceText {
        pattern: String,
        replacement: String,
        source: Option<PathBuf>,
    },
    ListFiles {
        directory: PathBuf,
        glob_pattern: Option<String>,
    },
    CurrentDirectory {
        cwd: PathBuf,
    },
    MakeDirectory {
        path: PathBuf,
    },
    CreateFile {
        path: PathBuf,
    },
    RemovePath {
        path: PathBuf,
        recursive: bool,
    },
    CopyPath {
        src: PathBuf,
        dst: PathBuf,
    },
    MovePath {
        src: PathBuf,
        dst: PathBuf,
    },
    Wait {
        duration: Duration,
    },
    /// v3 Pure-English Stream Transforms:
    ReverseLines,
    NumberLines,
    ConvertCase {
        uppercase: bool,
    },
    SplitColumn {
        delimiter: String,
        column: usize,
    },
    JoinLines {
        separator: String,
    },
    /// v5 Zero-Symbol Pure-English Pattern Stream Filters:
    KeepLinesMatchingPattern {
        pattern: String,
    },
    ReplacePattern {
        pattern: String,
        replacement: String,
    },
}

impl PreparedBuiltin {
    /// Executes the streaming built-in against `stdin`, `stdout`, and `stderr`.
    /// Gracefully exits with code 0 on downstream `BrokenPipe` (`EPIPE`), matching POSIX tools.
    pub fn execute(
        self,
        stdin: Box<dyn Read + Send>,
        mut stdout: Box<dyn Write + Send>,
        mut stderr: Box<dyn Write + Send>,
        cancel_flag: Arc<AtomicBool>,
    ) -> i32 {
        match self {
            PreparedBuiltin::Show { output } => {
                if let Err(e) = writeln!(stdout, "{}", output) {
                    if e.kind() != io::ErrorKind::BrokenPipe {
                        let _ = writeln!(stderr, "hsb: show error: {}", e);
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::FindText {
                pattern,
                source,
                ignore_case,
            } => {
                let regex = match RegexBuilder::new(&pattern)
                    .case_insensitive(ignore_case)
                    .build()
                {
                    Ok(re) => re,
                    Err(_) => {
                        // Fall back to literal escaped regex if user passed unescaped regex chars
                        match RegexBuilder::new(&regex::escape(&pattern))
                            .case_insensitive(ignore_case)
                            .build()
                        {
                            Ok(re) => re,
                            Err(e) => {
                                let _ = writeln!(stderr, "hsb: invalid search pattern: {}", e);
                                return 2;
                            }
                        }
                    }
                };

                let reader: Box<dyn BufRead> = match open_source_or_stdin(source, stdin, &mut stderr)
                {
                    Ok(r) => r,
                    Err(code) => return code,
                };

                let mut matched_any = false;
                for line_res in reader.lines() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    match line_res {
                        Ok(line) => {
                            if regex.is_match(&line) {
                                matched_any = true;
                                if let Err(e) = writeln!(stdout, "{}", line) {
                                    if e.kind() == io::ErrorKind::BrokenPipe {
                                        return 0;
                                    }
                                    let _ = writeln!(stderr, "hsb: write error: {}", e);
                                    return 1;
                                }
                            }
                        }
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: read error: {}", e);
                            return 1;
                        }
                    }
                }
                let _ = stdout.flush();
                // POSIX grep parity: 0 if at least one match, 1 if no matches
                if matched_any {
                    0
                } else {
                    1
                }
            }

            PreparedBuiltin::SortLines { reverse, unique } => {
                let reader = BufReader::new(stdin);
                let mut lines = Vec::new();
                for line_res in reader.lines() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    match line_res {
                        Ok(line) => lines.push(line),
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: sort read error: {}", e);
                            return 1;
                        }
                    }
                }
                lines.sort();
                if unique {
                    lines.dedup();
                }
                if reverse {
                    lines.reverse();
                }
                for line in lines {
                    if let Err(e) = writeln!(stdout, "{}", line) {
                        if e.kind() == io::ErrorKind::BrokenPipe {
                            return 0;
                        }
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::UniqueLines => {
                let reader = BufReader::new(stdin);
                let mut seen = HashSet::new();
                for line_res in reader.lines() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    match line_res {
                        Ok(line) => {
                            if seen.insert(line.clone()) {
                                if let Err(e) = writeln!(stdout, "{}", line) {
                                    if e.kind() == io::ErrorKind::BrokenPipe {
                                        return 0;
                                    }
                                    return 1;
                                }
                            }
                        }
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: unique read error: {}", e);
                            return 1;
                        }
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::Count { mode, source } => {
                let mut reader: Box<dyn BufRead> =
                    match open_source_or_stdin(source, stdin, &mut stderr) {
                        Ok(r) => r,
                        Err(code) => return code,
                    };

                let mut count: usize = 0;
                let mut buf = [0u8; 8192];
                match mode {
                    CountMode::Bytes => loop {
                        if cancel_flag.load(Ordering::Relaxed) {
                            return 130;
                        }
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => count += n,
                            Err(e) => {
                                let _ = writeln!(stderr, "hsb: count error: {}", e);
                                return 1;
                            }
                        }
                    },
                    CountMode::Lines => {
                        let mut line = String::new();
                        loop {
                            if cancel_flag.load(Ordering::Relaxed) {
                                return 130;
                            }
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(0) => break,
                                Ok(_) => count += 1,
                                Err(e) => {
                                    let _ = writeln!(stderr, "hsb: count error: {}", e);
                                    return 1;
                                }
                            }
                        }
                    }
                    CountMode::Words => {
                        for line_res in reader.lines() {
                            if cancel_flag.load(Ordering::Relaxed) {
                                return 130;
                            }
                            match line_res {
                                Ok(l) => count += l.split_whitespace().count(),
                                Err(e) => {
                                    let _ = writeln!(stderr, "hsb: count error: {}", e);
                                    return 1;
                                }
                            }
                        }
                    }
                }

                let _ = writeln!(stdout, "{}", count);
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::ReadFile { path } => {
                let mut file = match File::open(&path) {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = writeln!(stderr, "hsb: cannot read '{}': {}", path.display(), e);
                        return 1;
                    }
                };
                // Stream in 16 KiB chunks directly into the pipe without loading file into RAM
                let mut buf = [0u8; 16 * 1024];
                loop {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    match file.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Err(e) = stdout.write_all(&buf[..n]) {
                                if e.kind() == io::ErrorKind::BrokenPipe {
                                    return 0;
                                }
                                let _ = writeln!(stderr, "hsb: write error: {}", e);
                                return 1;
                            }
                        }
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: read error: {}", e);
                            return 1;
                        }
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::FirstLines { count, source } => {
                let reader = match open_source_or_stdin(source, stdin, &mut stderr) {
                    Ok(r) => r,
                    Err(code) => return code,
                };
                for (idx, line_res) in reader.lines().enumerate() {
                    if idx >= count {
                        break;
                    }
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    match line_res {
                        Ok(line) => {
                            if let Err(e) = writeln!(stdout, "{}", line) {
                                if e.kind() == io::ErrorKind::BrokenPipe {
                                    return 0;
                                }
                                return 1;
                            }
                        }
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: read error: {}", e);
                            return 1;
                        }
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::LastLines { count, source } => {
                let reader = match open_source_or_stdin(source, stdin, &mut stderr) {
                    Ok(r) => r,
                    Err(code) => return code,
                };
                // Sliding ring buffer of capacity `count` -> O(count) memory even on multi-GB logs!
                let mut ring: VecDeque<String> = VecDeque::with_capacity(count.max(1));
                for line_res in reader.lines() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    match line_res {
                        Ok(line) => {
                            if count > 0 {
                                if ring.len() == count {
                                    ring.pop_front();
                                }
                                ring.push_back(line);
                            }
                        }
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: read error: {}", e);
                            return 1;
                        }
                    }
                }
                for line in ring {
                    if let Err(e) = writeln!(stdout, "{}", line) {
                        if e.kind() == io::ErrorKind::BrokenPipe {
                            return 0;
                        }
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::ReplaceText {
                pattern,
                replacement,
                source,
            } => {
                let re = RegexBuilder::new(&pattern)
                    .build()
                    .or_else(|_| RegexBuilder::new(&regex::escape(&pattern)).build());
                let re = match re {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = writeln!(stderr, "hsb: invalid replace pattern: {}", e);
                        return 2;
                    }
                };

                let reader = match open_source_or_stdin(source, stdin, &mut stderr) {
                    Ok(r) => r,
                    Err(code) => return code,
                };

                for line_res in reader.lines() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    match line_res {
                        Ok(line) => {
                            let replaced = re.replace_all(&line, replacement.as_str());
                            if let Err(e) = writeln!(stdout, "{}", replaced) {
                                if e.kind() == io::ErrorKind::BrokenPipe {
                                    return 0;
                                }
                                return 1;
                            }
                        }
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: read error: {}", e);
                            return 1;
                        }
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::ListFiles {
                directory,
                glob_pattern,
            } => {
                if let Some(pat) = glob_pattern {
                    match expand_glob(&pat, Some(&directory)) {
                        Ok(files) => {
                            for f in files {
                                if let Err(e) = writeln!(stdout, "{}", f) {
                                    if e.kind() == io::ErrorKind::BrokenPipe {
                                        return 0;
                                    }
                                    return 1;
                                }
                            }
                            let _ = stdout.flush();
                            0
                        }
                        Err(e) => {
                            let _ = writeln!(stderr, "hsb: glob error: {}", e);
                            1
                        }
                    }
                } else {
                    let entries = match fs::read_dir(&directory) {
                        Ok(e) => e,
                        Err(e) => {
                            let _ = writeln!(
                                stderr,
                                "hsb: cannot list '{}': {}",
                                directory.display(),
                                e
                            );
                            return 1;
                        }
                    };
                    let mut names: Vec<String> = entries
                        .filter_map(|e| e.ok())
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect();
                    names.sort();
                    for name in names {
                        if let Err(e) = writeln!(stdout, "{}", name) {
                            if e.kind() == io::ErrorKind::BrokenPipe {
                                return 0;
                            }
                            return 1;
                        }
                    }
                    let _ = stdout.flush();
                    0
                }
            }

            PreparedBuiltin::CurrentDirectory { cwd } => {
                let _ = writeln!(stdout, "{}", cwd.display());
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::MakeDirectory { path } => match fs::create_dir_all(&path) {
                Ok(_) => 0,
                Err(e) => {
                    let _ = writeln!(
                        stderr,
                        "hsb: failed to create directory '{}': {}",
                        path.display(),
                        e
                    );
                    1
                }
            },

            PreparedBuiltin::CreateFile { path } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(parent);
                    }
                }
                match OpenOptions::new().create(true).append(true).open(&path) {
                    Ok(_) => 0,
                    Err(e) => {
                        let _ =
                            writeln!(stderr, "hsb: failed to create '{}': {}", path.display(), e);
                        1
                    }
                }
            }

            PreparedBuiltin::RemovePath { path, recursive } => {
                let res = if path.is_dir() {
                    if recursive {
                        fs::remove_dir_all(&path)
                    } else {
                        fs::remove_dir(&path)
                    }
                } else {
                    fs::remove_file(&path)
                };
                match res {
                    Ok(_) => 0,
                    Err(e) => {
                        let _ =
                            writeln!(stderr, "hsb: failed to remove '{}': {}", path.display(), e);
                        1
                    }
                }
            }

            PreparedBuiltin::CopyPath { src, dst } => {
                if src.is_dir() {
                    if let Err(e) = copy_dir_recursive(&src, &dst) {
                        let _ = writeln!(stderr, "hsb: copy failed: {}", e);
                        return 1;
                    }
                    0
                } else {
                    match fs::copy(&src, &dst) {
                        Ok(_) => 0,
                        Err(e) => {
                            let _ = writeln!(
                                stderr,
                                "hsb: failed to copy '{}' to '{}': {}",
                                src.display(),
                                dst.display(),
                                e
                            );
                            1
                        }
                    }
                }
            }

            PreparedBuiltin::MovePath { src, dst } => match fs::rename(&src, &dst) {
                Ok(_) => 0,
                Err(e) => {
                    let _ = writeln!(
                        stderr,
                        "hsb: failed to move '{}' to '{}': {}",
                        src.display(),
                        dst.display(),
                        e
                    );
                    1
                }
            },

            PreparedBuiltin::Wait { duration } => {
                let slice = Duration::from_millis(25);
                let mut elapsed = Duration::ZERO;
                while elapsed < duration {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    let rem = duration.saturating_sub(elapsed);
                    let step = rem.min(slice);
                    thread::sleep(step);
                    elapsed += step;
                }
                0
            }

            PreparedBuiltin::ReverseLines => {
                let reader = BufReader::new(stdin);
                let lines: Vec<String> = reader.lines().map_while(Result::ok).collect();
                for line in lines.into_iter().rev() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    if let Err(e) = writeln!(stdout, "{}", line) {
                        if e.kind() == io::ErrorKind::BrokenPipe {
                            return 0;
                        }
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::NumberLines => {
                let reader = BufReader::new(stdin);
                for (idx, line) in reader.lines().map_while(Result::ok).enumerate() {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    if let Err(e) = writeln!(stdout, "{:>6}\t{}", idx + 1, line) {
                        if e.kind() == io::ErrorKind::BrokenPipe {
                            return 0;
                        }
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::ConvertCase { uppercase } => {
                let reader = BufReader::new(stdin);
                for line in reader.lines().map_while(Result::ok) {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    let converted = if uppercase {
                        line.to_uppercase()
                    } else {
                        line.to_lowercase()
                    };
                    if let Err(e) = writeln!(stdout, "{}", converted) {
                        if e.kind() == io::ErrorKind::BrokenPipe {
                            return 0;
                        }
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::SplitColumn { delimiter, column } => {
                let reader = BufReader::new(stdin);
                let col_idx = column.saturating_sub(1);
                for line in reader.lines().map_while(Result::ok) {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return 130;
                    }
                    let field = if delimiter.is_empty() {
                        line.split_whitespace().nth(col_idx).unwrap_or("")
                    } else {
                        line.split(&delimiter).nth(col_idx).unwrap_or("")
                    };
                    if let Err(e) = writeln!(stdout, "{}", field) {
                        if e.kind() == io::ErrorKind::BrokenPipe {
                            return 0;
                        }
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::JoinLines { separator } => {
                let reader = BufReader::new(stdin);
                let lines: Vec<String> = reader.lines().map_while(Result::ok).collect();
                if let Err(e) = writeln!(stdout, "{}", lines.join(&separator)) {
                    if e.kind() != io::ErrorKind::BrokenPipe {
                        return 1;
                    }
                }
                let _ = stdout.flush();
                0
            }

            PreparedBuiltin::KeepLinesMatchingPattern { pattern } => {
                crate::builders::patterns::keep_lines_matching(&pattern, stdin, &mut stdout)
            }

            PreparedBuiltin::ReplacePattern {
                pattern,
                replacement,
            } => crate::builders::patterns::replace_pattern_stream(
                &pattern,
                &replacement,
                stdin,
                &mut stdout,
            ),
        }
    }
}

fn open_source_or_stdin(
    source: Option<PathBuf>,
    stdin: Box<dyn Read + Send>,
    stderr: &mut Box<dyn Write + Send>,
) -> Result<Box<dyn BufRead>, i32> {
    match source {
        Some(path) => match File::open(&path) {
            Ok(f) => Ok(Box::new(BufReader::new(f))),
            Err(e) => {
                let _ = writeln!(stderr, "hsb: cannot open '{}': {}", path.display(), e);
                Err(1)
            }
        },
        None => Ok(Box::new(BufReader::new(stdin))),
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    for entry in WalkDir::new(src) {
        let entry = entry?;
        let rel = entry
            .path()
            .strip_prefix(src)
            .unwrap_or_else(|_| entry.path());
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}
