//! Grammar Introspection Registry (`src/grammar/registry.rs`)
//!
//! Central metadata registry exposing every built-in verb, object pipeline stage,
//! universal builder, package manager verb, and legacy shim with its syntax template,
//! typed parameters (`FilePath`, `DirPath`, `String`, `Number`, `Port`, `ProcessName`, `Url`),
//! human description, and predictive next-token engine for Phase 4's `ratatui` TUI
//! and live REPL autocompletion.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CommandCategory {
    Core,
    TextStream,
    ObjectPipeline,
    Filesystem,
    JobControl,
    SystemBuilder,
    PackageManager,
    Interop,
    LegacyShim,
    ControlFlow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ParamType {
    FilePath,
    DirPath,
    String,
    Number,
    Port,
    ProcessName,
    Url,
    ConfigKey,
    ModuleName,
    ServiceName,
    PackageName,
    FieldName,
    Operator,
    ScheduleInterval,
    ArchivePath,
    CommandString,
    JobId,
    VarName,
    Expression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ParamSpec {
    pub name: &'static str,
    pub param_type: ParamType,
    pub optional: bool,
    pub keyword_prefix: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CommandSpec {
    pub verb: &'static str,
    pub category: CommandCategory,
    pub syntax: &'static str,
    pub description: &'static str,
    pub params: &'static [ParamSpec],
    pub next_tokens: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prediction {
    pub token: String,
    pub hint: String,
    pub category: CommandCategory,
    pub expected_param: Option<ParamType>,
}

const REGISTRY: &[CommandSpec] = &[
    // --- Core & Variables ---
    CommandSpec {
        verb: "set",
        category: CommandCategory::Core,
        syntax: "set <name> to <expression>",
        description: "Assigns a variable, list, map, or indexed element.",
        params: &[
            ParamSpec { name: "name", param_type: ParamType::VarName, optional: false, keyword_prefix: None },
            ParamSpec { name: "value", param_type: ParamType::Expression, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to", "config key", "item", "key", "environment"],
    },
    CommandSpec {
        verb: "export",
        category: CommandCategory::Core,
        syntax: "export <NAME> as <value>",
        description: "Exports an environment variable to child processes.",
        params: &[
            ParamSpec { name: "name", param_type: ParamType::VarName, optional: false, keyword_prefix: None },
            ParamSpec { name: "value", param_type: ParamType::Expression, optional: false, keyword_prefix: Some("as") },
        ],
        next_tokens: &["as", "to"],
    },
    CommandSpec {
        verb: "show",
        category: CommandCategory::Core,
        syntax: "show <expression>",
        description: "Prints evaluated text, lists, maps, or interpolated strings.",
        params: &[ParamSpec { name: "value", param_type: ParamType::Expression, optional: false, keyword_prefix: None }],
        next_tokens: &["open ports", "current directory", "contents of", "jobs"],
    },
    CommandSpec {
        verb: "load script",
        category: CommandCategory::Core,
        syntax: "load script \"<path.hsb>\"",
        description: "Sources and executes another .hsb script in the current scope.",
        params: &[ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "load module",
        category: CommandCategory::PackageManager,
        syntax: "load module \"<package>\"",
        description: "Loads an installed Hashbrowny module from ~/.hsb/packages/.",
        params: &[ParamSpec { name: "package", param_type: ParamType::ModuleName, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    // --- Streaming Text Processing ---
    CommandSpec {
        verb: "find text",
        category: CommandCategory::TextStream,
        syntax: "find text \"<pattern>\" [in \"<file>\"] [ignoring case]",
        description: "Streams lines matching a pattern/regex from a file or upstream pipe.",
        params: &[
            ParamSpec { name: "pattern", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "file", param_type: ParamType::FilePath, optional: true, keyword_prefix: Some("in") },
        ],
        next_tokens: &["in", "ignoring case", "then", "saving output to"],
    },
    CommandSpec {
        verb: "sort lines",
        category: CommandCategory::TextStream,
        syntax: "sort lines [in reverse] [unique]",
        description: "Sorts streamed text lines.",
        params: &[],
        next_tokens: &["in reverse", "unique", "then", "saving output to"],
    },
    CommandSpec {
        verb: "unique lines",
        category: CommandCategory::TextStream,
        syntax: "unique lines",
        description: "Deduplicates streamed text lines.",
        params: &[],
        next_tokens: &["then", "saving output to"],
    },
    CommandSpec {
        verb: "count",
        category: CommandCategory::TextStream,
        syntax: "count [lines|words|bytes] [in \"<file>\"]",
        description: "Counts lines, words, bytes, or records in a stream/file.",
        params: &[ParamSpec { name: "file", param_type: ParamType::FilePath, optional: true, keyword_prefix: Some("in") }],
        next_tokens: &["lines", "words", "bytes", "in"],
    },
    CommandSpec {
        verb: "read file",
        category: CommandCategory::TextStream,
        syntax: "read file \"<path>\"",
        description: "Streams file contents in bounded chunks.",
        params: &[ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["then", "saving output to"],
    },
    CommandSpec {
        verb: "first",
        category: CommandCategory::TextStream,
        syntax: "first <N> lines [of \"<file>\"]",
        description: "Emits the first N lines or structured records.",
        params: &[
            ParamSpec { name: "count", param_type: ParamType::Number, optional: false, keyword_prefix: None },
            ParamSpec { name: "file", param_type: ParamType::FilePath, optional: true, keyword_prefix: Some("of") },
        ],
        next_tokens: &["lines", "lines of"],
    },
    CommandSpec {
        verb: "last",
        category: CommandCategory::TextStream,
        syntax: "last <N> lines [of \"<file>\"]",
        description: "Emits the last N lines or structured records using a bounded ring buffer.",
        params: &[
            ParamSpec { name: "count", param_type: ParamType::Number, optional: false, keyword_prefix: None },
            ParamSpec { name: "file", param_type: ParamType::FilePath, optional: true, keyword_prefix: Some("of") },
        ],
        next_tokens: &["lines", "lines of"],
    },
    CommandSpec {
        verb: "replace text",
        category: CommandCategory::TextStream,
        syntax: "replace text \"<old>\" with \"<new>\" [in \"<file>\"]",
        description: "Performs streaming regex/literal text replacement.",
        params: &[
            ParamSpec { name: "old", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "new", param_type: ParamType::String, optional: false, keyword_prefix: Some("with") },
            ParamSpec { name: "file", param_type: ParamType::FilePath, optional: true, keyword_prefix: Some("in") },
        ],
        next_tokens: &["with", "in", "then"],
    },
    // --- Phase 2 Structured Object Pipeline ---
    CommandSpec {
        verb: "get processes",
        category: CommandCategory::ObjectPipeline,
        syntax: "get processes [where <field> <op> <value>]",
        description: "Enumerates running OS processes (pid, name, state, memory) as structured objects.",
        params: &[ParamSpec { name: "field", param_type: ParamType::FieldName, optional: true, keyword_prefix: Some("where") }],
        next_tokens: &["where", "then", "as json", "as table"],
    },
    CommandSpec {
        verb: "where",
        category: CommandCategory::ObjectPipeline,
        syntax: "where <field> <operator> <value>",
        description: "Filters structured pipeline objects by field comparison (supports byte units like 500mb).",
        params: &[
            ParamSpec { name: "field", param_type: ParamType::FieldName, optional: false, keyword_prefix: None },
            ParamSpec { name: "op", param_type: ParamType::Operator, optional: false, keyword_prefix: None },
            ParamSpec { name: "value", param_type: ParamType::Expression, optional: false, keyword_prefix: None },
        ],
        next_tokens: &["equals", "is greater than", "is less than", "contains", "then"],
    },
    CommandSpec {
        verb: "select",
        category: CommandCategory::ObjectPipeline,
        syntax: "select <field1>, <field2>, ...",
        description: "Projects specific fields from each structured object in the pipeline.",
        params: &[ParamSpec { name: "fields", param_type: ParamType::FieldName, optional: false, keyword_prefix: None }],
        next_tokens: &["then", "as json", "as table", "saving output to"],
    },
    CommandSpec {
        verb: "sort by",
        category: CommandCategory::ObjectPipeline,
        syntax: "sort by <field> [in reverse]",
        description: "Sorts structured objects in the pipeline by a named field.",
        params: &[ParamSpec { name: "field", param_type: ParamType::FieldName, optional: false, keyword_prefix: None }],
        next_tokens: &["in reverse", "descending", "then", "as json", "as table"],
    },
    CommandSpec {
        verb: "as json",
        category: CommandCategory::ObjectPipeline,
        syntax: "as json",
        description: "Serializes structured pipeline objects to pretty JSON.",
        params: &[],
        next_tokens: &["saving output to", "then"],
    },
    CommandSpec {
        verb: "as table",
        category: CommandCategory::ObjectPipeline,
        syntax: "as table",
        description: "Formats structured pipeline objects as an aligned ASCII table.",
        params: &[],
        next_tokens: &["saving output to", "then"],
    },
    CommandSpec {
        verb: "from json",
        category: CommandCategory::ObjectPipeline,
        syntax: "from json",
        description: "Parses upstream JSON text into structured pipeline objects.",
        params: &[],
        next_tokens: &["then", "where", "select", "sort by"],
    },
    // --- Filesystem ---
    CommandSpec {
        verb: "list files",
        category: CommandCategory::Filesystem,
        syntax: "list files [in \"<dir>\"] [matching \"<glob>\"]",
        description: "Lists directory contents or recursive glob matches.",
        params: &[
            ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: true, keyword_prefix: Some("in") },
            ParamSpec { name: "glob", param_type: ParamType::String, optional: true, keyword_prefix: Some("matching") },
        ],
        next_tokens: &["in", "matching", "then"],
    },
    CommandSpec {
        verb: "change directory to",
        category: CommandCategory::Filesystem,
        syntax: "change directory to \"<dir>\"",
        description: "Changes the current working directory.",
        params: &[ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "make directory",
        category: CommandCategory::Filesystem,
        syntax: "make directory \"<path>\"",
        description: "Creates a directory and missing parent folders.",
        params: &[ParamSpec { name: "path", param_type: ParamType::DirPath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "create file",
        category: CommandCategory::Filesystem,
        syntax: "create file \"<path>\"",
        description: "Creates an empty file if it does not exist.",
        params: &[ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "remove",
        category: CommandCategory::Filesystem,
        syntax: "remove \"<path>\" [recursively]",
        description: "Deletes a file or directory.",
        params: &[ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["recursively"],
    },
    CommandSpec {
        verb: "copy",
        category: CommandCategory::Filesystem,
        syntax: "copy \"<src>\" to \"<dst>\" | copy <expr> to clipboard",
        description: "Copies files/directories or copies text/objects to the system clipboard.",
        params: &[
            ParamSpec { name: "src", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "dst", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to", "to clipboard"],
    },
    CommandSpec {
        verb: "move",
        category: CommandCategory::Filesystem,
        syntax: "move \"<src>\" to \"<dst>\"",
        description: "Moves or renames a file or directory.",
        params: &[
            ParamSpec { name: "src", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "dst", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    // --- Universal Cross-OS Builders ---
    CommandSpec {
        verb: "set config key",
        category: CommandCategory::SystemBuilder,
        syntax: "set config key \"<path>\" to <value>",
        description: "Writes a persistent setting (Win32 Registry on Windows; atomic ~/.config/hsb/registry.db on Linux/macOS).",
        params: &[
            ParamSpec { name: "key", param_type: ParamType::ConfigKey, optional: false, keyword_prefix: None },
            ParamSpec { name: "value", param_type: ParamType::Expression, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    CommandSpec {
        verb: "read config key",
        category: CommandCategory::SystemBuilder,
        syntax: "read config key \"<path>\"",
        description: "Reads a setting from the cross-OS registry/config store.",
        params: &[ParamSpec { name: "key", param_type: ParamType::ConfigKey, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "delete config key",
        category: CommandCategory::SystemBuilder,
        syntax: "delete config key \"<path>\"",
        description: "Deletes a key from the cross-OS registry/config store.",
        params: &[ParamSpec { name: "key", param_type: ParamType::ConfigKey, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "list config keys",
        category: CommandCategory::SystemBuilder,
        syntax: "list config keys [under \"<prefix>\"]",
        description: "Lists stored config keys as structured objects.",
        params: &[ParamSpec { name: "prefix", param_type: ParamType::ConfigKey, optional: true, keyword_prefix: Some("under") }],
        next_tokens: &["under", "then"],
    },
    CommandSpec {
        verb: "schedule",
        category: CommandCategory::SystemBuilder,
        syntax: "schedule \"<script.hsb>\" every <N> <minutes|hours|days> | at \"<HH:MM>\" [as \"<name>\"]",
        description: "Schedules a .hsb script using systemd timers/cron, Windows Task Scheduler, or launchd.",
        params: &[
            ParamSpec { name: "script", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "interval", param_type: ParamType::ScheduleInterval, optional: false, keyword_prefix: Some("every") },
        ],
        next_tokens: &["every", "at", "as"],
    },
    CommandSpec {
        verb: "list scheduled tasks",
        category: CommandCategory::SystemBuilder,
        syntax: "list scheduled tasks",
        description: "Lists scheduled Hashbrowny tasks as structured objects.",
        params: &[],
        next_tokens: &["then", "where"],
    },
    CommandSpec {
        verb: "unschedule",
        category: CommandCategory::SystemBuilder,
        syntax: "unschedule \"<name>\"",
        description: "Removes a scheduled Hashbrowny task.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "paste from clipboard",
        category: CommandCategory::SystemBuilder,
        syntax: "paste from clipboard",
        description: "Reads text from the universal system clipboard.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "show open ports",
        category: CommandCategory::SystemBuilder,
        syntax: "show open ports",
        description: "Lists active listening sockets (protocol, address, port, pid, process) as structured objects.",
        params: &[],
        next_tokens: &["then", "where", "select", "sort by"],
    },
    CommandSpec {
        verb: "stop process on port",
        category: CommandCategory::SystemBuilder,
        syntax: "stop process on port <N>",
        description: "Sends a termination signal to the process listening on TCP/UDP port N.",
        params: &[ParamSpec { name: "port", param_type: ParamType::Port, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "fetch json from",
        category: CommandCategory::SystemBuilder,
        syntax: "fetch json from \"<url>\"",
        description: "Fetches JSON over HTTP/HTTPS/file URL into structured pipeline objects.",
        params: &[ParamSpec { name: "url", param_type: ParamType::Url, optional: false, keyword_prefix: None }],
        next_tokens: &["then", "where", "select"],
    },
    CommandSpec {
        verb: "download",
        category: CommandCategory::SystemBuilder,
        syntax: "download \"<url>\" to \"<path>\"",
        description: "Downloads a remote URL to a local file path.",
        params: &[
            ParamSpec { name: "url", param_type: ParamType::Url, optional: false, keyword_prefix: None },
            ParamSpec { name: "dest", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    CommandSpec {
        verb: "compress",
        category: CommandCategory::SystemBuilder,
        syntax: "compress \"<src>\" to \"<dest.zip|tar.gz>\"",
        description: "Compresses a file or directory into a .zip or .tar.gz archive.",
        params: &[
            ParamSpec { name: "src", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "dest", param_type: ParamType::ArchivePath, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    CommandSpec {
        verb: "extract",
        category: CommandCategory::SystemBuilder,
        syntax: "extract \"<archive>\" to \"<dest>\"",
        description: "Extracts a .zip or .tar.gz archive safely into a destination folder.",
        params: &[
            ParamSpec { name: "archive", param_type: ParamType::ArchivePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "dest", param_type: ParamType::DirPath, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    // --- PowerShell & System Package/Service Interop ---
    CommandSpec {
        verb: "run powershell",
        category: CommandCategory::Interop,
        syntax: "run powershell \"<command>\"",
        description: "Executes PowerShell and parses JSON output into structured Hashbrowny objects.",
        params: &[ParamSpec { name: "command", param_type: ParamType::CommandString, optional: false, keyword_prefix: None }],
        next_tokens: &["then", "where", "select"],
    },
    CommandSpec {
        verb: "install package",
        category: CommandCategory::SystemBuilder,
        syntax: "install package \"<name>\"",
        description: "Installs a native OS package (apt/dnf/pacman/winget/brew).",
        params: &[ParamSpec { name: "package", param_type: ParamType::PackageName, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "install module",
        category: CommandCategory::PackageManager,
        syntax: "install module \"<pkg-or-git-url>\"",
        description: "Installs a reusable Hashbrowny .hsb module into ~/.hsb/packages/.",
        params: &[ParamSpec { name: "module", param_type: ParamType::ModuleName, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "remove module",
        category: CommandCategory::PackageManager,
        syntax: "remove module \"<pkg>\"",
        description: "Removes an installed Hashbrowny module from manifest, lockfile, and ~/.hsb/packages/.",
        params: &[ParamSpec { name: "module", param_type: ParamType::ModuleName, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "start service",
        category: CommandCategory::SystemBuilder,
        syntax: "start service \"<name>\"",
        description: "Starts a system service (systemd, Windows SCM, or launchd).",
        params: &[ParamSpec { name: "service", param_type: ParamType::ServiceName, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "stop service",
        category: CommandCategory::SystemBuilder,
        syntax: "stop service \"<name>\"",
        description: "Stops a system service.",
        params: &[ParamSpec { name: "service", param_type: ParamType::ServiceName, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    // --- Job Control ---
    CommandSpec {
        verb: "jobs",
        category: CommandCategory::JobControl,
        syntax: "jobs",
        description: "Lists active and stopped background jobs.",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "foreground",
        category: CommandCategory::JobControl,
        syntax: "foreground [job <id>]",
        description: "Brings a stopped or background job into the foreground with TTY handoff.",
        params: &[ParamSpec { name: "job_id", param_type: ParamType::JobId, optional: true, keyword_prefix: Some("job") }],
        next_tokens: &["job"],
    },
    CommandSpec {
        verb: "background",
        category: CommandCategory::JobControl,
        syntax: "background [job <id>]",
        description: "Resumes a stopped job in the background.",
        params: &[ParamSpec { name: "job_id", param_type: ParamType::JobId, optional: true, keyword_prefix: Some("job") }],
        next_tokens: &["job"],
    },
    CommandSpec {
        verb: "kill job",
        category: CommandCategory::JobControl,
        syntax: "kill job <id>",
        description: "Terminates a background/stopped job.",
        params: &[ParamSpec { name: "job_id", param_type: ParamType::JobId, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    // --- Legacy Shims ---
    CommandSpec {
        verb: "ipconfig",
        category: CommandCategory::LegacyShim,
        syntax: "ipconfig",
        description: "Legacy shim: displays network interface addresses across Linux/macOS/Windows.",
        params: &[],
        next_tokens: &["then", "saving output to"],
    },
    CommandSpec {
        verb: "pbcopy",
        category: CommandCategory::LegacyShim,
        syntax: "pbcopy [text]",
        description: "Legacy shim: copies stdin or arguments to the universal clipboard.",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "pbpaste",
        category: CommandCategory::LegacyShim,
        syntax: "pbpaste",
        description: "Legacy shim: writes universal clipboard contents to stdout.",
        params: &[],
        next_tokens: &["then", "saving output to"],
    },
    CommandSpec {
        verb: "clip",
        category: CommandCategory::LegacyShim,
        syntax: "clip [text]",
        description: "Legacy Windows shim: copies stdin or arguments to the universal clipboard.",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "dir",
        category: CommandCategory::LegacyShim,
        syntax: "dir [path]",
        description: "Legacy shim: lists directory contents.",
        params: &[ParamSpec { name: "path", param_type: ParamType::DirPath, optional: true, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "open",
        category: CommandCategory::LegacyShim,
        syntax: "open \"<file-or-url>\"",
        description: "Legacy macOS shim: opens a file or URL in the default desktop handler.",
        params: &[ParamSpec { name: "target", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "notify",
        category: CommandCategory::SystemBuilder,
        syntax: "notify \"<title>\" with \"<message>\"",
        description: "Displays a native desktop notification (osascript on macOS, notify-send on Linux, PowerShell toast on Windows).",
        params: &[
            ParamSpec { name: "title", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "message", param_type: ParamType::String, optional: false, keyword_prefix: Some("with") },
        ],
        next_tokens: &["with"],
    },
    CommandSpec {
        verb: "spotlight search",
        category: CommandCategory::SystemBuilder,
        syntax: "spotlight search \"<query>\" [in \"<dir>\"]",
        description: "Performs instant file search (mdfind on macOS, plocate/walkdir on Linux/Windows) returning structured file objects.",
        params: &[
            ParamSpec { name: "query", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: true, keyword_prefix: Some("in") },
        ],
        next_tokens: &["in", "then", "where", "select"],
    },
    CommandSpec {
        verb: "open app",
        category: CommandCategory::SystemBuilder,
        syntax: "open app \"<name>\"",
        description: "Launches a desktop application across macOS, Linux, and Windows.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "open url",
        category: CommandCategory::SystemBuilder,
        syntax: "open url \"<url>\"",
        description: "Opens a URL in the system default browser.",
        params: &[ParamSpec { name: "url", param_type: ParamType::Url, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "keep awake",
        category: CommandCategory::SystemBuilder,
        syntax: "keep awake for <N> <seconds|minutes> | while running \"<cmd>\"",
        description: "Prevents system sleep using caffeinate (macOS), systemd-inhibit (Linux), or SetThreadExecutionState (Windows).",
        params: &[ParamSpec { name: "duration", param_type: ParamType::Number, optional: false, keyword_prefix: Some("for") }],
        next_tokens: &["for", "while running"],
    },
    CommandSpec {
        verb: "mdfind",
        category: CommandCategory::LegacyShim,
        syntax: "mdfind [-onlyin <dir>] <query>",
        description: "Legacy macOS shim: runs cross-OS Spotlight file search.",
        params: &[ParamSpec { name: "query", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["then", "saving output to"],
    },
    CommandSpec {
        verb: "defaults",
        category: CommandCategory::LegacyShim,
        syntax: "defaults <read|write|delete> <domain> <key> [value]",
        description: "Legacy macOS shim: routes plist preferences through the cross-OS registry store.",
        params: &[ParamSpec { name: "domain", param_type: ParamType::ConfigKey, optional: false, keyword_prefix: None }],
        next_tokens: &["read", "write", "delete"],
    },
    CommandSpec {
        verb: "caffeinate",
        category: CommandCategory::LegacyShim,
        syntax: "caffeinate [-t <secs>] [command]",
        description: "Legacy macOS shim: prevents system sleep via cross-OS Keep Awake builder.",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "say",
        category: CommandCategory::LegacyShim,
        syntax: "say \"<text>\"",
        description: "Structured English output and macOS speech synthesis shim.",
        params: &[ParamSpec { name: "text", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    // --- Control Flow ---
    CommandSpec {
        verb: "if",
        category: CommandCategory::ControlFlow,
        syntax: "if <condition> then ... [else ...] end",
        description: "Conditional branch block.",
        params: &[ParamSpec { name: "condition", param_type: ParamType::Expression, optional: false, keyword_prefix: None }],
        next_tokens: &["equals", "is greater than", "is less than", "exists", "then"],
    },
    CommandSpec {
        verb: "for each",
        category: CommandCategory::ControlFlow,
        syntax: "for each <item> in <iterable> do ... end",
        description: "Iterates over lists, maps, globs, or text lines.",
        params: &[ParamSpec { name: "item", param_type: ParamType::VarName, optional: false, keyword_prefix: None }],
        next_tokens: &["in", "do"],
    },
    CommandSpec {
        verb: "while",
        category: CommandCategory::ControlFlow,
        syntax: "while <condition> do ... end",
        description: "Repeats block while condition holds.",
        params: &[ParamSpec { name: "condition", param_type: ParamType::Expression, optional: false, keyword_prefix: None }],
        next_tokens: &["do"],
    },
    CommandSpec {
        verb: "repeat",
        category: CommandCategory::ControlFlow,
        syntax: "repeat <N> times do ... end",
        description: "Repeats block N times.",
        params: &[ParamSpec { name: "count", param_type: ParamType::Number, optional: false, keyword_prefix: None }],
        next_tokens: &["times"],
    },
    CommandSpec {
        verb: "try",
        category: CommandCategory::ControlFlow,
        syntax: "try ... on error as <err> ... end",
        description: "Catches runtime errors and non-zero command failures.",
        params: &[],
        next_tokens: &["on error"],
    },
    CommandSpec {
        verb: "define function",
        category: CommandCategory::ControlFlow,
        syntax: "define function <name> with <params> do ... end",
        description: "Defines a reusable Hashbrowny function.",
        params: &[ParamSpec { name: "name", param_type: ParamType::VarName, optional: false, keyword_prefix: None }],
        next_tokens: &["with", "do"],
    },
    // --- v2 Universal Cross-OS Feature Matrix ---
    CommandSpec {
        verb: "query json",
        category: CommandCategory::ObjectPipeline,
        syntax: "query json \"<path>\" in \"<file>\"",
        description: "Queries a JSON, YAML, or TOML file by dot/index path.",
        params: &[
            ParamSpec { name: "path", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("in") },
        ],
        next_tokens: &["in"],
    },
    CommandSpec {
        verb: "set json",
        category: CommandCategory::ObjectPipeline,
        syntax: "set json \"<path>\" in \"<file>\" to <value>",
        description: "Updates a field in a JSON, YAML, or TOML file atomically.",
        params: &[
            ParamSpec { name: "path", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("in") },
            ParamSpec { name: "value", param_type: ParamType::Expression, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["in", "to"],
    },
    CommandSpec {
        verb: "get system info",
        category: CommandCategory::ObjectPipeline,
        syntax: "get system info",
        description: "Returns structured host OS, arch, hostname, CPU cores, and uptime.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "get cpu usage",
        category: CommandCategory::ObjectPipeline,
        syntax: "get cpu usage",
        description: "Returns structured CPU cores, load averages, and utilization.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "get memory usage",
        category: CommandCategory::ObjectPipeline,
        syntax: "get memory usage",
        description: "Returns structured RAM total, used, available bytes, and percent.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "get disk usage",
        category: CommandCategory::ObjectPipeline,
        syntax: "get disk usage",
        description: "Returns structured mounted volumes/drives and disk capacity.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "link",
        category: CommandCategory::Filesystem,
        syntax: "link \"<src>\" to \"<dest>\"",
        description: "Creates a cross-platform symbolic link.",
        params: &[
            ParamSpec { name: "src", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "dest", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    CommandSpec {
        verb: "make executable",
        category: CommandCategory::Filesystem,
        syntax: "make \"<file>\" executable",
        description: "Marks a script or binary executable across platforms.",
        params: &[ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["executable"],
    },
    CommandSpec {
        verb: "add to user path",
        category: CommandCategory::SystemBuilder,
        syntax: "add \"<dir>\" to user path",
        description: "Persistently adds a directory to the user's PATH.",
        params: &[ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: false, keyword_prefix: None }],
        next_tokens: &["to user path"],
    },
    CommandSpec {
        verb: "remove from user path",
        category: CommandCategory::SystemBuilder,
        syntax: "remove \"<dir>\" from user path",
        description: "Removes a directory from the user's persistent PATH.",
        params: &[ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: false, keyword_prefix: None }],
        next_tokens: &["from user path"],
    },
    CommandSpec {
        verb: "list path entries",
        category: CommandCategory::SystemBuilder,
        syntax: "list path entries",
        description: "Lists PATH directories as structured objects.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "log event",
        category: CommandCategory::SystemBuilder,
        syntax: "log event \"<message>\" with level \"info\"",
        description: "Appends a structured audit/event entry to the platform log.",
        params: &[ParamSpec { name: "message", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["with level"],
    },
    CommandSpec {
        verb: "get event logs",
        category: CommandCategory::ObjectPipeline,
        syntax: "get event logs [where level is \"error\"]",
        description: "Queries structured audit/event logs as pipeline records.",
        params: &[],
        next_tokens: &["where", "then"],
    },
    CommandSpec {
        verb: "save secret",
        category: CommandCategory::SystemBuilder,
        syntax: "save secret \"<key>\" as \"<value>\"",
        description: "Stores a secret in Keychain / secret-tool / DPAPI / locked vault.",
        params: &[
            ParamSpec { name: "key", param_type: ParamType::ConfigKey, optional: false, keyword_prefix: None },
            ParamSpec { name: "value", param_type: ParamType::String, optional: false, keyword_prefix: Some("as") },
        ],
        next_tokens: &["as"],
    },
    CommandSpec {
        verb: "read secret",
        category: CommandCategory::SystemBuilder,
        syntax: "read secret \"<key>\"",
        description: "Retrieves a secret from the cross-OS secret vault.",
        params: &[ParamSpec { name: "key", param_type: ParamType::ConfigKey, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "delete secret",
        category: CommandCategory::SystemBuilder,
        syntax: "delete secret \"<key>\"",
        description: "Deletes a stored secret from the cross-OS secret vault.",
        params: &[ParamSpec { name: "key", param_type: ParamType::ConfigKey, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "trash",
        category: CommandCategory::Filesystem,
        syntax: "trash \"<path>\"",
        description: "Safely moves a file or folder into the OS Trash / Recycle Bin.",
        params: &[ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "empty trash",
        category: CommandCategory::Filesystem,
        syntax: "empty trash",
        description: "Empties the OS Trash directory.",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "preview",
        category: CommandCategory::SystemBuilder,
        syntax: "preview \"<file>\"",
        description: "Renders a QuickLook preview (metadata, JSON/CSV table, or highlighted text).",
        params: &[ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "run wasm",
        category: CommandCategory::PackageManager,
        syntax: "run wasm \"<plugin.wasm>\"",
        description: "Runs a sandboxed WebAssembly plugin via the capability-scoped wasmi ABI.",
        params: &[ParamSpec { name: "plugin", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["with", "then"],
    },
    // --- v3 Pure-English Terminal Dictionary, Spreadsheets, Databases & DevOps ---
    CommandSpec {
        verb: "show details for",
        category: CommandCategory::Filesystem,
        syntax: "show details for \"<path>\"",
        description: "Displays file/directory metadata (stat: size, type, permissions, owner, mtime).",
        params: &[ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "compare files",
        category: CommandCategory::TextStream,
        syntax: "compare files \"<left>\" and \"<right>\"",
        description: "Compares two files line-by-line returning structured diff records.",
        params: &[
            ParamSpec { name: "left", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "right", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("and") },
        ],
        next_tokens: &["and", "then"],
    },
    CommandSpec {
        verb: "change permissions of",
        category: CommandCategory::Filesystem,
        syntax: "change permissions of \"<path>\" to \"executable\"",
        description: "Changes file permissions using plain English ('executable', 'read only', 'private').",
        params: &[
            ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "mode", param_type: ParamType::String, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    CommandSpec {
        verb: "change owner of",
        category: CommandCategory::Filesystem,
        syntax: "change owner of \"<path>\" to \"<user>\"",
        description: "Changes owner of a file or directory across Unix/Windows.",
        params: &[
            ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None },
            ParamSpec { name: "user", param_type: ParamType::String, optional: false, keyword_prefix: Some("to") },
        ],
        next_tokens: &["to"],
    },
    CommandSpec {
        verb: "find files named",
        category: CommandCategory::Filesystem,
        syntax: "find files named \"<pattern>\" in \"<dir>\"",
        description: "Recursively searches directory returning matching file Records.",
        params: &[
            ParamSpec { name: "pattern", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: true, keyword_prefix: Some("in") },
        ],
        next_tokens: &["in", "then"],
    },
    CommandSpec {
        verb: "show folder size of",
        category: CommandCategory::Filesystem,
        syntax: "show folder size of \"<dir>\"",
        description: "Calculates recursive disk size and file/directory counts (du).",
        params: &[ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: false, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "remove duplicate lines",
        category: CommandCategory::TextStream,
        syntax: "remove duplicate lines",
        description: "Deduplicates adjacent identical lines in a stream (uniq).",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "reverse lines",
        category: CommandCategory::TextStream,
        syntax: "reverse lines",
        description: "Reverses line order of a text stream (tac).",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "number lines",
        category: CommandCategory::TextStream,
        syntax: "number lines",
        description: "Prepends 1-based line numbers to a text stream (nl).",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "convert to uppercase",
        category: CommandCategory::TextStream,
        syntax: "convert to uppercase",
        description: "Converts text stream characters to uppercase.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "convert to lowercase",
        category: CommandCategory::TextStream,
        syntax: "convert to lowercase",
        description: "Converts text stream characters to lowercase.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "split by",
        category: CommandCategory::TextStream,
        syntax: "split by \"<delim>\" taking column <N>",
        description: "Splits lines by delimiter and extracts 1-based column N (cut/awk).",
        params: &[
            ParamSpec { name: "delimiter", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "column", param_type: ParamType::Number, optional: false, keyword_prefix: Some("taking column") },
        ],
        next_tokens: &["taking column"],
    },
    CommandSpec {
        verb: "join lines with",
        category: CommandCategory::TextStream,
        syntax: "join lines with \"<sep>\"",
        description: "Joins streamed lines with a separator string (paste).",
        params: &[ParamSpec { name: "separator", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "check connection to",
        category: CommandCategory::SystemBuilder,
        syntax: "check connection to \"<host>\" count 2",
        description: "Pings a host returning structured latency and packet-loss telemetry.",
        params: &[ParamSpec { name: "host", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["count", "then"],
    },
    CommandSpec {
        verb: "trace route to",
        category: CommandCategory::SystemBuilder,
        syntax: "trace route to \"<host>\"",
        description: "Traces network hops to a remote host (traceroute/tracert).",
        params: &[ParamSpec { name: "host", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "lookup domain",
        category: CommandCategory::SystemBuilder,
        syntax: "lookup domain \"<domain>\"",
        description: "Resolves DNS A/AAAA records for a hostname in pure Rust.",
        params: &[ParamSpec { name: "domain", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "show network interfaces",
        category: CommandCategory::ObjectPipeline,
        syntax: "show network interfaces",
        description: "Lists network interfaces and IP addresses as structured Records.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "test port",
        category: CommandCategory::SystemBuilder,
        syntax: "test port <N> on \"<host>\"",
        description: "Tests TCP connectivity and latency to a host port.",
        params: &[
            ParamSpec { name: "port", param_type: ParamType::Port, optional: false, keyword_prefix: None },
            ParamSpec { name: "host", param_type: ParamType::String, optional: false, keyword_prefix: Some("on") },
        ],
        next_tokens: &["on"],
    },
    CommandSpec {
        verb: "show current user",
        category: CommandCategory::Core,
        syntax: "show current user",
        description: "Prints the active OS user account (whoami).",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "show system uptime",
        category: CommandCategory::ObjectPipeline,
        syntax: "show system uptime",
        description: "Returns structured OS uptime seconds and formatted duration.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "show kernel version",
        category: CommandCategory::Core,
        syntax: "show kernel version",
        description: "Prints OS kernel and architecture details (uname -a).",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "set hostname to",
        category: CommandCategory::SystemBuilder,
        syntax: "set hostname to \"<name>\"",
        description: "Configures the system hostname across Linux, macOS, and Windows.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "how do i",
        category: CommandCategory::Core,
        syntax: "how do i \"<query>\"",
        description: "Searches pure-English Hashbrowny syntax templates with synonym matching.",
        params: &[ParamSpec { name: "query", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "read spreadsheet",
        category: CommandCategory::ObjectPipeline,
        syntax: "read spreadsheet \"<file.csv>\"",
        description: "Parses an RFC-4180 CSV spreadsheet into typed structured Records.",
        params: &[ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "save as spreadsheet",
        category: CommandCategory::ObjectPipeline,
        syntax: "save as spreadsheet \"<file.csv>\"",
        description: "Writes structured pipeline Records to an RFC-4180 CSV file.",
        params: &[ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "read json lines",
        category: CommandCategory::ObjectPipeline,
        syntax: "read json lines \"<file.jsonl>\"",
        description: "Reads newline-delimited JSON objects into structured Records.",
        params: &[ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "save as json lines",
        category: CommandCategory::ObjectPipeline,
        syntax: "save as json lines \"<file.jsonl>\"",
        description: "Writes structured pipeline Records to a JSONL file.",
        params: &[ParamSpec { name: "file", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "group by",
        category: CommandCategory::ObjectPipeline,
        syntax: "group by <field>",
        description: "Groups structured Records by a field returning { field, count, items }.",
        params: &[ParamSpec { name: "field", param_type: ParamType::FieldName, optional: false, keyword_prefix: None }],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "calculate",
        category: CommandCategory::ObjectPipeline,
        syntax: "calculate sum of <field> [grouped by <field>]",
        description: "Computes sum, average, minimum, maximum, or count over pipeline Records.",
        params: &[ParamSpec { name: "field", param_type: ParamType::FieldName, optional: false, keyword_prefix: Some("of") }],
        next_tokens: &["sum of", "average of", "minimum of", "maximum of", "count of", "grouped by"],
    },
    CommandSpec {
        verb: "create table",
        category: CommandCategory::SystemBuilder,
        syntax: "create table \"<tbl>\" in database \"<db>\" with columns [\"id int\", \"name\"]",
        description: "Creates a SQLite database table in pure English without raw SQL.",
        params: &[
            ParamSpec { name: "table", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "db", param_type: ParamType::FilePath, optional: false, keyword_prefix: Some("in database") },
        ],
        next_tokens: &["in database", "with columns"],
    },
    CommandSpec {
        verb: "insert row",
        category: CommandCategory::SystemBuilder,
        syntax: "insert row {\"name\": \"Alice\"} into database \"<db>\" table \"<tbl>\"",
        description: "Inserts a typed map Record into a SQLite table without raw SQL.",
        params: &[ParamSpec { name: "row", param_type: ParamType::Expression, optional: false, keyword_prefix: None }],
        next_tokens: &["into database"],
    },
    CommandSpec {
        verb: "get rows from database",
        category: CommandCategory::ObjectPipeline,
        syntax: "get rows from database \"<db>\" table \"<tbl>\"",
        description: "Reads all SQLite table rows as structured Records for where/sort/select.",
        params: &[ParamSpec { name: "db", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["table", "then"],
    },
    CommandSpec {
        verb: "update rows in database",
        category: CommandCategory::SystemBuilder,
        syntax: "update rows in database \"<db>\" table \"<tbl>\" setting <col> to <val> where <col> equals <v>",
        description: "Updates matching rows in a SQLite table in pure English.",
        params: &[ParamSpec { name: "db", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["table", "setting", "where"],
    },
    CommandSpec {
        verb: "delete rows from database",
        category: CommandCategory::SystemBuilder,
        syntax: "delete rows from database \"<db>\" table \"<tbl>\" where <col> equals <v>",
        description: "Deletes matching rows from a SQLite table in pure English.",
        params: &[ParamSpec { name: "db", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["table", "where"],
    },
    CommandSpec {
        verb: "show repository status",
        category: CommandCategory::ObjectPipeline,
        syntax: "show repository status",
        description: "Lists Git working tree changes as structured Records.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "save all changes with message",
        category: CommandCategory::SystemBuilder,
        syntax: "save all changes with message \"<msg>\"",
        description: "Stages all changes and creates a Git commit in pure English.",
        params: &[ParamSpec { name: "message", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "upload changes",
        category: CommandCategory::SystemBuilder,
        syntax: "upload changes",
        description: "Pushes local Git commits to the remote repository.",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "download latest changes",
        category: CommandCategory::SystemBuilder,
        syntax: "download latest changes",
        description: "Pulls latest Git commits from the remote repository.",
        params: &[],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "create branch",
        category: CommandCategory::SystemBuilder,
        syntax: "create branch \"<name>\"",
        description: "Creates and checks out a new Git branch.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "switch to branch",
        category: CommandCategory::SystemBuilder,
        syntax: "switch to branch \"<name>\"",
        description: "Switches the working tree to an existing Git branch.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "show commit history",
        category: CommandCategory::ObjectPipeline,
        syntax: "show commit history last 10",
        description: "Lists recent Git commits as structured Records.",
        params: &[],
        next_tokens: &["last", "then"],
    },
    CommandSpec {
        verb: "list running containers",
        category: CommandCategory::ObjectPipeline,
        syntax: "list running containers",
        description: "Lists running Docker/Podman containers as structured Records.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "list all containers",
        category: CommandCategory::ObjectPipeline,
        syntax: "list all containers",
        description: "Lists all Docker/Podman containers as structured Records.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "start container",
        category: CommandCategory::SystemBuilder,
        syntax: "start container \"<name>\"",
        description: "Starts a Docker or Podman container.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "stop container",
        category: CommandCategory::SystemBuilder,
        syntax: "stop container \"<name>\"",
        description: "Stops a running Docker or Podman container.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "show logs for container",
        category: CommandCategory::SystemBuilder,
        syntax: "show logs for container \"<name>\"",
        description: "Displays stdout/stderr logs for a Docker or Podman container.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &[],
    },
    CommandSpec {
        verb: "list container images",
        category: CommandCategory::ObjectPipeline,
        syntax: "list container images",
        description: "Lists local Docker or Podman container images.",
        params: &[],
        next_tokens: &["then"],
    },
    CommandSpec {
        verb: "on remote server",
        category: CommandCategory::Interop,
        syntax: "on remote server \"user@host\" run \"<cmd>\"",
        description: "Executes a command on a remote SSH server returning structured status/output.",
        params: &[
            ParamSpec { name: "host", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "command", param_type: ParamType::CommandString, optional: false, keyword_prefix: Some("run") },
        ],
        next_tokens: &["port", "using key", "run"],
    },
    CommandSpec {
        verb: "on all servers in",
        category: CommandCategory::Interop,
        syntax: "on all servers in <hosts_list> run \"<cmd>\"",
        description: "Runs a command concurrently across a fleet of SSH servers.",
        params: &[
            ParamSpec { name: "hosts", param_type: ParamType::Expression, optional: false, keyword_prefix: None },
            ParamSpec { name: "command", param_type: ParamType::CommandString, optional: false, keyword_prefix: Some("run") },
        ],
        next_tokens: &["run", "then"],
    },
    CommandSpec {
        verb: "send to remote server",
        category: CommandCategory::Interop,
        syntax: "send \"<local>\" to remote server \"user@host\" at \"<remote>\"",
        description: "Uploads a local file or directory to a remote server via SCP.",
        params: &[ParamSpec { name: "local", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["to remote server", "at"],
    },
    CommandSpec {
        verb: "fetch from remote server",
        category: CommandCategory::Interop,
        syntax: "fetch \"<remote>\" from remote server \"user@host\" to \"<local>\"",
        description: "Downloads a remote file via SCP in pure English.",
        params: &[ParamSpec { name: "remote", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["from remote server", "to"],
    },
    CommandSpec {
        verb: "watch folder",
        category: CommandCategory::Filesystem,
        syntax: "watch folder \"<dir>\" matching \"*.rs\" and whenever files change run \"<cmd>\"",
        description: "Watches a directory for file changes and runs a Hashbrowny command.",
        params: &[ParamSpec { name: "dir", param_type: ParamType::DirPath, optional: false, keyword_prefix: None }],
        next_tokens: &["matching", "and whenever files change run"],
    },
    CommandSpec {
        verb: "hash file",
        category: CommandCategory::SystemBuilder,
        syntax: "hash file \"<path>\" with sha256",
        description: "Computes cryptographic SHA-256 hex digest of a file.",
        params: &[ParamSpec { name: "path", param_type: ParamType::FilePath, optional: false, keyword_prefix: None }],
        next_tokens: &["with sha256"],
    },
    CommandSpec {
        verb: "hash text",
        category: CommandCategory::SystemBuilder,
        syntax: "hash text \"<str>\" with sha256",
        description: "Computes cryptographic SHA-256 hex digest of a string.",
        params: &[ParamSpec { name: "text", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["with sha256"],
    },
    CommandSpec {
        verb: "generate secret",
        category: CommandCategory::SystemBuilder,
        syntax: "generate secret length 32",
        description: "Generates a cryptographically random URL-safe secret token.",
        params: &[],
        next_tokens: &["length"],
    },
    // --- v4 Interactive CLI Prompts, Spinners & Progress Bars ---
    CommandSpec {
        verb: "ask",
        category: CommandCategory::Core,
        syntax: "ask \"<prompt>\" default \"<val>\" saving to <var>",
        description: "Prompts the user for input and stores the answer in a variable.",
        params: &[
            ParamSpec { name: "prompt", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "var", param_type: ParamType::VarName, optional: false, keyword_prefix: Some("saving to") },
        ],
        next_tokens: &["default", "saving to"],
    },
    CommandSpec {
        verb: "ask secret",
        category: CommandCategory::Core,
        syntax: "ask secret \"<prompt>\" saving to <var>",
        description: "Prompts for masked secret/password input without echoing plaintext.",
        params: &[
            ParamSpec { name: "prompt", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "var", param_type: ParamType::VarName, optional: false, keyword_prefix: Some("saving to") },
        ],
        next_tokens: &["saving to"],
    },
    CommandSpec {
        verb: "confirm",
        category: CommandCategory::Core,
        syntax: "confirm \"<prompt>\" default yes saving to <var>",
        description: "Prompts for yes/no confirmation returning a boolean true/false.",
        params: &[
            ParamSpec { name: "prompt", param_type: ParamType::String, optional: false, keyword_prefix: None },
            ParamSpec { name: "var", param_type: ParamType::VarName, optional: false, keyword_prefix: Some("saving to") },
        ],
        next_tokens: &["default yes", "default no", "saving to"],
    },
    CommandSpec {
        verb: "choose one from",
        category: CommandCategory::Core,
        syntax: "choose one from [\"a\", \"b\"] with prompt \"Pick\" saving to <var>",
        description: "Displays an interactive arrow-key selector (or numbered menu fallback).",
        params: &[
            ParamSpec { name: "options", param_type: ParamType::Expression, optional: false, keyword_prefix: None },
            ParamSpec { name: "var", param_type: ParamType::VarName, optional: false, keyword_prefix: Some("saving to") },
        ],
        next_tokens: &["with prompt", "saving to"],
    },
    CommandSpec {
        verb: "with spinner",
        category: CommandCategory::Core,
        syntax: "with spinner \"<message>\" run <command>",
        description: "Runs a command while displaying a live animated terminal spinner.",
        params: &[ParamSpec { name: "message", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["run"],
    },
    CommandSpec {
        verb: "test",
        category: CommandCategory::ControlFlow,
        syntax: "test \"<name>\" do ... end",
        description: "Defines an isolated unit test block run by `hsb test`.",
        params: &[ParamSpec { name: "name", param_type: ParamType::String, optional: false, keyword_prefix: None }],
        next_tokens: &["do"],
    },
    CommandSpec {
        verb: "assert",
        category: CommandCategory::ControlFlow,
        syntax: "assert <condition>",
        description: "Asserts a Hashbrowny condition (equality, file exists, output contains).",
        params: &[ParamSpec { name: "condition", param_type: ParamType::Expression, optional: false, keyword_prefix: None }],
        next_tokens: &["equals", "contains", "exists", "with message"],
    },
];

pub fn global_registry() -> &'static [CommandSpec] {
    REGISTRY
}

pub fn find_command(verb: &str) -> Option<&'static CommandSpec> {
    let lower = verb.trim().to_ascii_lowercase();
    REGISTRY
        .iter()
        .find(|spec| spec.verb.eq_ignore_ascii_case(&lower))
}

pub fn all_completion_phrases() -> Vec<&'static str> {
    REGISTRY.iter().map(|spec| spec.verb).collect()
}

/// Predicts valid next tokens/arguments given the current partial input line
/// (split on the last `then` stage if inside a pipeline).
pub fn predict_next_tokens(input: &str) -> Vec<Prediction> {
    let active_stage = input
        .rsplit(" then ")
        .next()
        .unwrap_or(input)
        .trim_start();
    let lower = active_stage.to_ascii_lowercase();

    // Empty stage: suggest top-level command verbs
    if lower.is_empty() {
        return REGISTRY
            .iter()
            .map(|spec| Prediction {
                token: spec.verb.to_string(),
                hint: spec.description.to_string(),
                category: spec.category,
                expected_param: spec.params.first().map(|p| p.param_type),
            })
            .collect();
    }

    // Match longest matching command verb prefix already typed
    let mut best_match: Option<&CommandSpec> = None;
    for spec in REGISTRY {
        if lower == spec.verb || lower.starts_with(&format!("{} ", spec.verb)) {
            if best_match.is_none_or(|b| spec.verb.len() > b.verb.len()) {
                best_match = Some(spec);
            }
        }
    }

    if let Some(spec) = best_match {
        let remainder = active_stage[spec.verb.len()..].trim();
        let mut predictions = Vec::new();
        for &tok in spec.next_tokens {
            if remainder.is_empty()
                || tok.starts_with(&remainder.to_ascii_lowercase())
                || !spec.next_tokens.is_empty()
            {
                let expected = spec
                    .params
                    .iter()
                    .find(|p| p.keyword_prefix == Some(tok))
                    .map(|p| p.param_type);
                predictions.push(Prediction {
                    token: tok.to_string(),
                    hint: spec.syntax.to_string(),
                    category: spec.category,
                    expected_param: expected,
                });
            }
        }
        if predictions.is_empty() {
            if let Some(first_param) = spec.params.first() {
                predictions.push(Prediction {
                    token: format!("<{}>", first_param.name),
                    hint: spec.syntax.to_string(),
                    category: spec.category,
                    expected_param: Some(first_param.param_type),
                });
            }
        }
        return predictions;
    }

    // Partial verb prefix match
    REGISTRY
        .iter()
        .filter(|spec| spec.verb.starts_with(&lower))
        .map(|spec| Prediction {
            token: spec.verb.to_string(),
            hint: spec.description.to_string(),
            category: spec.category,
            expected_param: spec.params.first().map(|p| p.param_type),
        })
        .collect()
}
