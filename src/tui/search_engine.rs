//! Google & YouTube-Style Instant Search Engine (`src/tui/search_engine.rs`)
//!
//! Powers live autocomplete suggestions, intent/synonym ranking, structured
//! `cat:` / `os:` filter chips, typo correction ("Did you mean...?"),
//! persistent `~/.hsb_search_history`, and cross-OS backend badges across
//! `hsb cheatsheet`, `hsb files`, and `hsb hub`.

use crate::grammar::registry::{global_registry, CommandCategory, CommandSpec};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

/// User-facing 10-category Atlas taxonomy used by the Command Atlas & filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AtlasCategory {
    All,
    FilesAndText,
    DataAndDb,
    DevOpsAndDocker,
    Kubernetes,
    NetworkAndDns,
    SystemAndOs,
    ProjectsAndWeb,
    SecurityAndCrypto,
    InteractiveAndTesting,
}

impl AtlasCategory {
    pub fn all() -> &'static [AtlasCategory] {
        &[
            AtlasCategory::All,
            AtlasCategory::FilesAndText,
            AtlasCategory::DataAndDb,
            AtlasCategory::DevOpsAndDocker,
            AtlasCategory::Kubernetes,
            AtlasCategory::NetworkAndDns,
            AtlasCategory::SystemAndOs,
            AtlasCategory::ProjectsAndWeb,
            AtlasCategory::SecurityAndCrypto,
            AtlasCategory::InteractiveAndTesting,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            AtlasCategory::All => "All",
            AtlasCategory::FilesAndText => "Files & Text",
            AtlasCategory::DataAndDb => "Data & DB",
            AtlasCategory::DevOpsAndDocker => "DevOps & Docker",
            AtlasCategory::Kubernetes => "Kubernetes",
            AtlasCategory::NetworkAndDns => "Network & DNS",
            AtlasCategory::SystemAndOs => "System & OS",
            AtlasCategory::ProjectsAndWeb => "Projects & Web",
            AtlasCategory::SecurityAndCrypto => "Security & Crypto",
            AtlasCategory::InteractiveAndTesting => "Interactive & Testing",
        }
    }

    pub fn filter_slug(self) -> &'static str {
        match self {
            AtlasCategory::All => "all",
            AtlasCategory::FilesAndText => "files",
            AtlasCategory::DataAndDb => "data",
            AtlasCategory::DevOpsAndDocker => "devops",
            AtlasCategory::Kubernetes => "k8s",
            AtlasCategory::NetworkAndDns => "network",
            AtlasCategory::SystemAndOs => "system",
            AtlasCategory::ProjectsAndWeb => "projects",
            AtlasCategory::SecurityAndCrypto => "security",
            AtlasCategory::InteractiveAndTesting => "testing",
        }
    }

    pub fn from_filter_token(tok: &str) -> Option<AtlasCategory> {
        match tok.trim().to_ascii_lowercase().as_str() {
            "all" => Some(AtlasCategory::All),
            "files" | "file" | "text" | "fs" => Some(AtlasCategory::FilesAndText),
            "data" | "db" | "database" | "csv" | "json" => Some(AtlasCategory::DataAndDb),
            "devops" | "docker" | "git" | "container" | "containers" | "remote" | "ssh" => {
                Some(AtlasCategory::DevOpsAndDocker)
            }
            "k8s" | "kube" | "kubernetes" | "cluster" => Some(AtlasCategory::Kubernetes),
            "net" | "network" | "dns" | "http" | "ports" => Some(AtlasCategory::NetworkAndDns),
            "sys" | "system" | "os" | "linux" | "windows" | "macos" | "hardware" => {
                Some(AtlasCategory::SystemAndOs)
            }
            "proj" | "project" | "projects" | "web" | "server" | "tui" => {
                Some(AtlasCategory::ProjectsAndWeb)
            }
            "sec" | "security" | "crypto" | "vault" | "secret" | "secrets" | "hash" => {
                Some(AtlasCategory::SecurityAndCrypto)
            }
            "int" | "interactive" | "test" | "testing" | "assert" | "prompt" => {
                Some(AtlasCategory::InteractiveAndTesting)
            }
            _ => None,
        }
    }

    pub fn classify(spec: &CommandSpec) -> AtlasCategory {
        let v = spec.verb;
        let d = spec.description.to_ascii_lowercase();

        // Security & Crypto
        if v.contains("secret")
            || v.contains("hash")
            || v.contains("vault")
            || v.contains("wifi password")
            || v == "lock screen"
            || v.contains("permissions")
            || v.contains("owner")
            || v.contains("encode")
            || v.contains("decode")
            || v == "generate uuid"
        {
            return AtlasCategory::SecurityAndCrypto;
        }

        // Interactive & Testing
        if v.starts_with("ask")
            || v == "confirm"
            || v.starts_with("choose")
            || v.starts_with("with spinner")
            || v.starts_with("test ")
            || v == "test"
            || v.starts_with("assert")
            || v == "watch and test"
            || v == "benchmark"
            || v == "sleep for"
            || v == "how do i"
        {
            return AtlasCategory::InteractiveAndTesting;
        }

        // Kubernetes
        if v.contains("cluster")
            || v.contains("manifest")
            || v.contains("deployment")
            || v.contains("pod")
            || v == "forward port"
            || v == "wait until url"
        {
            return AtlasCategory::Kubernetes;
        }

        // DevOps & Docker
        if v.contains("docker")
            || v.contains("container")
            || v.contains("image")
            || v.contains("stack")
            || v.contains("service")
            || v.contains("repository")
            || v.contains("changes")
            || v.contains("branch")
            || v.contains("commit")
            || v.contains("remote server")
            || v.contains("all servers")
            || v.contains("deploy project")
            || v.contains("github workflow")
            || v.contains("gitignore")
            || (v.starts_with("execute") && d.contains("container"))
        {
            return AtlasCategory::DevOpsAndDocker;
        }

        // Data & DB
        if v.contains("spreadsheet")
            || v.contains("json")
            || v.contains("database")
            || v.contains("table")
            || v.contains("rows")
            || v == "group by"
            || v == "calculate"
            || matches!(spec.category, CommandCategory::ObjectPipeline)
        {
            return AtlasCategory::DataAndDb;
        }

        // Network & DNS
        if v.contains("port")
            || v.contains("url")
            || v.contains("connection")
            || v.contains("route")
            || v.contains("domain")
            || v.contains("network")
            || v.contains("ip")
            || v.contains("arp")
            || v.contains("dns")
            || v.contains("wake device")
            || v == "download"
            || v.contains("weather")
            || v.contains("qr code")
        {
            return AtlasCategory::NetworkAndDns;
        }

        // Projects & Web
        if v.contains("project")
            || v == "serve folder"
            || v == "listen on port"
            || v.starts_with("when ")
            || v.starts_with("respond ")
            || v == "count code lines"
            || v.contains("readme")
            || v.contains("module")
            || v.starts_with("open cheatsheet")
            || v.starts_with("open file explorer")
            || v.starts_with("open mission control")
            || v == "monitor"
            || v.contains("note")
            || v.contains("bookmark")
            || v == "jump to"
        {
            return AtlasCategory::ProjectsAndWeb;
        }

        // Files & Text
        if matches!(
            spec.category,
            CommandCategory::Filesystem | CommandCategory::TextStream
        ) || v.contains("file")
            || v.contains("folder")
            || v.contains("snapshot")
            || v.contains("pattern")
            || v.contains("lines")
            || v.contains("compress")
            || v.contains("extract")
            || v.contains("trash")
            || v == "recycle bin"
            || v == "empty recycle bin"
            || v == "preview"
            || v == "spotlight search"
            || v == "compare files"
            || v == "link"
            || v == "make"
            || v == "resolve full path of"
            || v.contains("empty file")
            || v.contains("temporary")
        {
            return AtlasCategory::FilesAndText;
        }

        AtlasCategory::SystemAndOs
    }
}

/// Cross-OS execution backend mapping shown in inspectors and search cards.
#[derive(Debug, Clone, Copy)]
pub struct CrossOsMapping {
    pub linux: &'static str,
    pub windows: &'static str,
    pub macos: &'static str,
    pub linux_native: bool,
    pub windows_native: bool,
    pub macos_native: bool,
}

pub fn cross_os_mapping(spec: &CommandSpec) -> CrossOsMapping {
    let v = spec.verb;
    match v {
        "notify" => CrossOsMapping {
            linux: "notify-send",
            windows: "PowerShell Toast / Balloon",
            macos: "osascript display notification",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "spotlight search" | "mdfind" => CrossOsMapping {
            linux: "plocate / locate / walkdir",
            windows: "PowerShell / walkdir",
            macos: "mdfind (Spotlight)",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "open app" | "open url" | "open" => CrossOsMapping {
            linux: "xdg-open / desktop entry",
            windows: "Start-Process / ShellExecute",
            macos: "open -a / open",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "keep awake" | "caffeinate" => CrossOsMapping {
            linux: "systemd-inhibit",
            windows: "Win32 SetThreadExecutionState",
            macos: "caffeinate",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "save secret" | "read secret" | "delete secret" => CrossOsMapping {
            linux: "secret-tool / ChaCha20 vault.db",
            windows: "Credential Manager / ChaCha20 vault.db",
            macos: "security Keychain / ChaCha20 vault.db",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "set config key" | "read config key" | "delete config key" => CrossOsMapping {
            linux: "~/.config/hsb/registry.db",
            windows: "Win32 Registry (winreg)",
            macos: "~/.config/hsb/registry.db / defaults",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "schedule" | "list scheduled tasks" | "unschedule" => CrossOsMapping {
            linux: "systemd user timers / cron",
            windows: "schtasks.exe",
            macos: "launchd LaunchAgents",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "copy to clipboard" | "paste from clipboard" | "pbcopy" | "pbpaste" | "clip" => {
            CrossOsMapping {
                linux: "wl-copy / xclip / xsel",
                windows: "PowerShell Set/Get-Clipboard",
                macos: "pbcopy / pbpaste",
                linux_native: true,
                windows_native: true,
                macos_native: true,
            }
        }
        "show open ports" | "stop process on port" => CrossOsMapping {
            linux: "ss / /proc/net + SIGTERM",
            windows: "netstat / Get-NetTCPConnection",
            macos: "lsof -i / kill",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "trash" | "empty trash" | "empty recycle bin" => CrossOsMapping {
            linux: "FreeDesktop ~/.local/share/Trash",
            windows: "Recycle Bin / SHFileOperation",
            macos: "~/.Trash / Finder",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "preview" => CrossOsMapping {
            linux: "Pure-Rust ANSI/Table Renderer",
            windows: "Pure-Rust ANSI/Table Renderer",
            macos: "QuickLook (qlmanage) / ANSI Renderer",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "add to user path" | "remove from user path" | "list path entries" => CrossOsMapping {
            linux: "~/.bashrc / ~/.zshrc / PATH",
            windows: "HKCU\\Environment PATH",
            macos: "~/.zshrc / /etc/paths",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "log event" | "get event logs" => CrossOsMapping {
            linux: "~/.config/hsb/events.jsonl",
            windows: "Windows Event Log / events.jsonl",
            macos: "~/.config/hsb/events.jsonl",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "run powershell" | "ipconfig" | "dir" | "cls" | "driverquery" | "systeminfo" | "ver" => {
            CrossOsMapping {
                linux: "Hashbrowny Cross-OS Shim",
                windows: "PowerShell / Win32 Native",
                macos: "Hashbrowny Cross-OS Shim",
                linux_native: false,
                windows_native: true,
                macos_native: false,
            }
        }
        "defaults" | "say" | "screencapture" => CrossOsMapping {
            linux: "Hashbrowny Cross-OS Shim / grim",
            windows: "Hashbrowny Shim / CopyFromScreen",
            macos: "macOS Native Tooling",
            linux_native: false,
            windows_native: false,
            macos_native: true,
        },
        "show block devices" | "show usb devices" | "show pci devices" | "show kernel logs"
        | "show loaded modules" => CrossOsMapping {
            linux: "lsblk / lsusb / lspci / dmesg / lsmod",
            windows: "WMI / PowerShell / driverquery",
            macos: "diskutil / system_profiler / kextstat",
            linux_native: true,
            windows_native: false,
            macos_native: false,
        },
        "service" => CrossOsMapping {
            linux: "systemd (systemctl)",
            windows: "Service Control Manager (sc.exe)",
            macos: "launchd (launchctl)",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        "package" => CrossOsMapping {
            linux: "apt / dnf / pacman",
            windows: "winget",
            macos: "Homebrew (brew)",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
        _ => CrossOsMapping {
            linux: "Pure-Rust / POSIX",
            windows: "Pure-Rust / Win32",
            macos: "Pure-Rust / Darwin",
            linux_native: true,
            windows_native: true,
            macos_native: true,
        },
    }
}

/// Checks whether a command matches an explicit `os:linux`, `os:windows`, or `os:macos` chip.
/// To make the OS chip genuinely useful as a filter, it matches commands with OS-specific
/// shims, native platform integrations, or explicit descriptions mentioning that OS.
pub fn matches_os_chip(spec: &CommandSpec, os: &str) -> bool {
    let mapping = cross_os_mapping(spec);
    let d = spec.description.to_ascii_lowercase();
    let v = spec.verb;
    let is_builder_or_shim = matches!(
        spec.category,
        CommandCategory::SystemBuilder | CommandCategory::LegacyShim
    );
    match os {
        "linux" => {
            (is_builder_or_shim && mapping.linux_native)
                || d.contains("linux")
                || d.contains("systemd")
                || d.contains("apt")
                || d.contains("lsblk")
                || v == "link"
                || v == "make"
        }
        "windows" => {
            (is_builder_or_shim && mapping.windows_native)
                || d.contains("windows")
                || d.contains("powershell")
                || d.contains("win32")
                || d.contains("registry")
                || d.contains("schtasks")
                || d.contains("winget")
                || d.contains("event log")
                || v == "run powershell"
        }
        "macos" => {
            (is_builder_or_shim && mapping.macos_native)
                || d.contains("macos")
                || d.contains("mac os")
                || d.contains("darwin")
                || d.contains("spotlight")
                || d.contains("launchd")
                || d.contains("homebrew")
                || d.contains("keychain")
                || d.contains("quicklook")
                || d.contains("caffeinate")
                || d.contains("defaults")
                || d.contains("say")
                || d.contains("screencapture")
        }
        _ => true,
    }
}

/// Parsed inline search query separating free-text terms from `cat:` and `os:` filter chips.
#[derive(Debug, Clone, Default)]
pub struct ParsedQuery {
    pub raw: String,
    pub terms: Vec<String>,
    pub category_chip: Option<AtlasCategory>,
    pub os_chip: Option<String>,
}

impl ParsedQuery {
    pub fn parse(raw: &str) -> Self {
        let mut parsed = ParsedQuery {
            raw: raw.to_string(),
            ..Default::default()
        };
        for token in raw.split_whitespace() {
            let lower = token.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("cat:") {
                if let Some(cat) = AtlasCategory::from_filter_token(rest) {
                    parsed.category_chip = Some(cat);
                    continue;
                }
            } else if let Some(rest) = lower.strip_prefix("os:") {
                match rest {
                    "linux" | "ubuntu" | "debian" => {
                        parsed.os_chip = Some("linux".to_string());
                        continue;
                    }
                    "windows" | "win" | "win32" | "pwsh" => {
                        parsed.os_chip = Some("windows".to_string());
                        continue;
                    }
                    "macos" | "mac" | "darwin" | "osx" => {
                        parsed.os_chip = Some("macos".to_string());
                        continue;
                    }
                    _ => {}
                }
            }
            parsed.terms.push(lower);
        }
        parsed
    }

    pub fn free_text(&self) -> String {
        self.terms.join(" ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    History,
    FilterChip,
    Intent,
    Command,
}

#[derive(Debug, Clone)]
pub struct SearchSuggestion {
    pub text: String,
    pub badge: String,
    pub kind: SuggestionKind,
}

#[derive(Debug, Clone)]
pub struct RankedCommand {
    pub spec: &'static CommandSpec,
    pub category: AtlasCategory,
    pub score: i64,
    pub cross_os: CrossOsMapping,
}

#[derive(Debug, Clone)]
pub struct SearchOutput {
    pub parsed: ParsedQuery,
    pub results: Vec<RankedCommand>,
    pub suggestions: Vec<SearchSuggestion>,
    pub did_you_mean: Option<String>,
}

/// Popular quick-discovery chips rendered on empty search.
pub const POPULAR_CHIPS: &[&str] = &[
    "cat:files",
    "cat:devops",
    "cat:data",
    "cat:network",
    "docker",
    "kill port",
    "unzip",
    "wifi",
    "backup",
];

/// Intent & synonym expansion dictionary mapping natural queries to canonical verbs.
const INTENT_SYNONYMS: &[(&str, &[&str])] = &[
    ("kill port", &["stop process on port", "show open ports"]),
    ("free port", &["stop process on port", "show open ports"]),
    ("unzip", &["extract", "compress"]),
    ("zip", &["compress", "extract"]),
    ("archive", &["compress", "extract"]),
    ("tar", &["compress", "extract"]),
    (
        "docker",
        &[
            "with docker and launch",
            "containerize project",
            "run image",
            "list running containers",
            "show container stats",
            "build image",
        ],
    ),
    (
        "container",
        &[
            "list running containers",
            "start container",
            "stop container",
            "show container stats",
            "containerize project",
        ],
    ),
    ("wifi", &["show wifi password for", "show network interfaces"]),
    ("password", &["save secret", "read secret", "show wifi password for", "generate secret"]),
    ("secret", &["save secret", "read secret", "delete secret", "generate secret"]),
    ("backup", &["snapshot folder", "restore snapshot", "list snapshots", "compress"]),
    ("snapshot", &["snapshot folder", "restore snapshot", "list snapshots", "delete snapshot"]),
    ("grep", &["find text", "keep lines matching pattern"]),
    ("search", &["find text", "find files", "spotlight search", "search notes for"]),
    ("csv", &["read spreadsheet", "save as spreadsheet", "group by", "calculate"]),
    ("spreadsheet", &["read spreadsheet", "save as spreadsheet"]),
    ("sql", &["create table", "insert row", "get rows", "update rows", "delete rows"]),
    ("sqlite", &["create table", "insert row", "get rows", "update rows", "delete rows"]),
    ("database", &["create table", "insert row", "get rows", "update rows", "delete rows"]),
    ("git", &["show repository status", "save all changes", "upload changes", "download latest changes", "create branch", "show commit history"]),
    ("k8s", &["list cluster pods", "list cluster services", "deploy manifest", "scale deployment"]),
    ("kubernetes", &["list cluster pods", "list cluster services", "deploy manifest"]),
    ("port", &["show open ports", "stop process on port", "test port", "forward port", "listen on port", "start project"]),
    ("http", &["fetch json from", "download", "serve folder", "listen on port", "load test url"]),
    ("server", &["start project", "serve folder", "listen on port", "on remote server"]),
    ("ssh", &["on remote server", "on all servers", "send to remote server", "fetch from remote server"]),
    ("trash", &["trash", "empty trash", "empty recycle bin", "clean project"]),
    ("clipboard", &["copy to clipboard", "paste from clipboard", "pbcopy", "pbpaste"]),
    ("env", &["show environment variables", "export", "read config key"]),
    ("weather", &["show weather for"]),
    ("qr", &["generate qr code for"]),
    ("hash", &["hash file", "hash text"]),
    ("uuid", &["generate uuid"]),
    ("chmod", &["change permissions of", "make"]),
    ("chown", &["change owner of"]),
    ("ping", &["check connection to"]),
    ("dns", &["lookup domain", "flush dns cache"]),
    ("toast", &["notify"]),
    ("notification", &["notify"]),
    ("sleep", &["sleep for", "keep awake"]),
    ("awake", &["keep awake", "caffeinate"]),
    ("translate", &["how do i", "encode", "decode"]),
    ("debug", &["run system doctor", "fix last error"]),
];

/// Stateful reusable instant search engine with persistent history.
#[derive(Debug, Clone)]
pub struct SearchEngine {
    history_path: PathBuf,
    history: Vec<String>,
}

impl Default for SearchEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchEngine {
    pub fn new() -> Self {
        let history_path = resolve_history_path();
        let history = load_history(&history_path);
        Self {
            history_path,
            history,
        }
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    pub fn history_path(&self) -> &PathBuf {
        &self.history_path
    }

    /// Saves a search query into recent history (`~/.hsb_search_history`).
    pub fn record_search(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        self.history.retain(|h| !h.eq_ignore_ascii_case(trimmed));
        self.history.insert(0, trimmed.to_string());
        if self.history.len() > 100 {
            self.history.truncate(100);
        }
        let _ = save_history(&self.history_path, &self.history);
    }

    /// Computes live category counts across all commands in `global_registry()`.
    pub fn category_counts(&self, os_chip: Option<&str>) -> Vec<(AtlasCategory, usize)> {
        let specs = global_registry();
        AtlasCategory::all()
            .iter()
            .map(|&cat| {
                let count = specs
                    .iter()
                    .filter(|spec| {
                        if let Some(os) = os_chip {
                            if !matches_os_chip(spec, os) {
                                return false;
                            }
                        }
                        cat == AtlasCategory::All || AtlasCategory::classify(spec) == cat
                    })
                    .count();
                (cat, count)
            })
            .collect()
    }

    /// Executes full ranking, autocomplete generation, and "Did you mean...?" correction.
    pub fn search(&self, raw_query: &str, active_category: AtlasCategory) -> SearchOutput {
        let parsed = ParsedQuery::parse(raw_query);
        let effective_cat = parsed.category_chip.unwrap_or(active_category);
        let free = parsed.free_text();

        // Collect intent target phrases matching free-text terms
        let mut synonym_targets: Vec<&'static str> = Vec::new();
        if !free.is_empty() {
            for &(key, targets) in INTENT_SYNONYMS {
                if free.contains(key) || parsed.terms.iter().any(|t| key.contains(t.as_str())) {
                    for &t in targets {
                        synonym_targets.push(t);
                    }
                }
            }
        }

        let mut ranked: Vec<RankedCommand> = Vec::new();
        for spec in global_registry() {
            let cat = AtlasCategory::classify(spec);
            if effective_cat != AtlasCategory::All && cat != effective_cat {
                continue;
            }
            if let Some(os) = parsed.os_chip.as_deref() {
                if !matches_os_chip(spec, os) {
                    continue;
                }
            }

            let score = if free.is_empty() {
                100 + self.history_boost(spec.verb)
            } else {
                let base = score_command(spec, cat, &free, &parsed.terms, &synonym_targets);
                if base <= 0 {
                    continue;
                }
                base + self.history_boost(spec.verb)
            };

            ranked.push(RankedCommand {
                spec,
                category: cat,
                score,
                cross_os: cross_os_mapping(spec),
            });
        }

        ranked.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.spec.verb.len().cmp(&b.spec.verb.len()))
                .then_with(|| a.spec.verb.cmp(b.spec.verb))
        });

        let did_you_mean = if !free.is_empty()
            && (ranked.is_empty() || ranked.first().is_some_and(|r| r.score < 320))
        {
            compute_did_you_mean(&free)
        } else {
            None
        };

        let suggestions = self.autocomplete_suggestions(raw_query, &ranked, 7);

        SearchOutput {
            parsed,
            results: ranked,
            suggestions,
            did_you_mean,
        }
    }

    fn history_boost(&self, verb: &str) -> i64 {
        let lower = verb.to_ascii_lowercase();
        for (idx, h) in self.history.iter().take(12).enumerate() {
            let hl = h.to_ascii_lowercase();
            if hl == lower || lower.contains(&hl) {
                return 35 - (idx as i64 * 2).min(24);
            }
        }
        0
    }

    /// Generates live Google/YouTube-style dropdown suggestions (history, chips, intents, verbs).
    pub fn autocomplete_suggestions(
        &self,
        raw_query: &str,
        ranked: &[RankedCommand],
        limit: usize,
    ) -> Vec<SearchSuggestion> {
        let trimmed = raw_query.trim();
        let lower = trimmed.to_ascii_lowercase();
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        // 1. Recent search history matches
        for h in &self.history {
            if out.len() >= limit {
                break;
            }
            if lower.is_empty() || h.to_ascii_lowercase().contains(&lower) {
                if seen.insert(h.to_ascii_lowercase()) {
                    out.push(SearchSuggestion {
                        text: h.clone(),
                        badge: "Recent".to_string(),
                        kind: SuggestionKind::History,
                    });
                }
            }
        }

        // 2. Inline filter chip suggestions when typing `cat:` or `os:` or empty
        let last_word = lower.split_whitespace().last().unwrap_or("");
        if last_word.starts_with("cat:") || last_word == "cat" {
            for cat in AtlasCategory::all().iter().skip(1) {
                if out.len() >= limit {
                    break;
                }
                let chip = format!("cat:{}", cat.filter_slug());
                if chip.contains(last_word) && seen.insert(chip.clone()) {
                    out.push(SearchSuggestion {
                        text: chip,
                        badge: cat.label().to_string(),
                        kind: SuggestionKind::FilterChip,
                    });
                }
            }
        } else if last_word.starts_with("os:") || last_word == "os" {
            for (chip, badge) in [
                ("os:linux", "Linux"),
                ("os:windows", "Windows"),
                ("os:macos", "macOS"),
            ] {
                if out.len() >= limit {
                    break;
                }
                if chip.contains(last_word) && seen.insert(chip.to_string()) {
                    out.push(SearchSuggestion {
                        text: chip.to_string(),
                        badge: badge.to_string(),
                        kind: SuggestionKind::FilterChip,
                    });
                }
            }
        }

        // 3. Popular / trending chips when empty
        if lower.is_empty() {
            for &chip in POPULAR_CHIPS {
                if out.len() >= limit {
                    break;
                }
                if seen.insert(chip.to_string()) {
                    let kind = if chip.contains(':') {
                        SuggestionKind::FilterChip
                    } else {
                        SuggestionKind::Intent
                    };
                    out.push(SearchSuggestion {
                        text: chip.to_string(),
                        badge: "Popular".to_string(),
                        kind,
                    });
                }
            }
        } else {
            // Matching intent phrases
            for &(intent, _) in INTENT_SYNONYMS {
                if out.len() >= limit {
                    break;
                }
                if intent.contains(&lower) && seen.insert(intent.to_string()) {
                    out.push(SearchSuggestion {
                        text: intent.to_string(),
                        badge: "Intent".to_string(),
                        kind: SuggestionKind::Intent,
                    });
                }
            }
        }

        // 4. Top-ranked registry commands
        for item in ranked {
            if out.len() >= limit {
                break;
            }
            if seen.insert(item.spec.verb.to_string()) {
                out.push(SearchSuggestion {
                    text: item.spec.verb.to_string(),
                    badge: item.category.label().to_string(),
                    kind: SuggestionKind::Command,
                });
            }
        }

        out
    }
}

fn score_command(
    spec: &CommandSpec,
    cat: AtlasCategory,
    free: &str,
    terms: &[String],
    synonym_targets: &[&str],
) -> i64 {
    let verb_l = spec.verb.to_ascii_lowercase();
    let syntax_l = spec.syntax.to_ascii_lowercase();
    let desc_l = spec.description.to_ascii_lowercase();
    let cat_l = cat.label().to_ascii_lowercase();
    let param_l: String = spec
        .params
        .iter()
        .map(|p| format!("{} {}", p.name, p.param_type.label()))
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();

    let mut score = 0i64;

    if verb_l == free {
        score += 2000;
    } else if verb_l.starts_with(free) {
        score += 1200;
    } else if verb_l.contains(free) {
        score += 800;
    }

    // Synonym boost
    for &target in synonym_targets {
        if verb_l == target || verb_l.contains(target) {
            score += 650;
            break;
        }
    }

    // All-terms scoring across verb, syntax, description, params, category
    let mut matched_terms = 0usize;
    for t in terms {
        if verb_l.contains(t.as_str()) {
            score += 260;
            matched_terms += 1;
        } else if syntax_l.contains(t.as_str()) {
            score += 180;
            matched_terms += 1;
        } else if desc_l.contains(t.as_str()) {
            score += 140;
            matched_terms += 1;
        } else if param_l.contains(t.as_str()) || cat_l.contains(t.as_str()) {
            score += 95;
            matched_terms += 1;
        } else if synonym_targets
            .iter()
            .any(|syn| verb_l.contains(syn) || desc_l.contains(syn))
        {
            score += 120;
            matched_terms += 1;
        }
    }

    if matched_terms == terms.len() && !terms.is_empty() {
        score += 220;
    }

    // Fuzzy subsequence fallback on verb
    if score == 0 {
        if let Some(sub) = fuzzy_subsequence(&verb_l, free) {
            score += 180 + sub;
        }
    }

    score
}

fn fuzzy_subsequence(haystack: &str, needle: &str) -> Option<i64> {
    if needle.is_empty() {
        return Some(0);
    }
    let mut n_chars = needle.chars();
    let mut cur = n_chars.next()?;
    let mut gap_penalty = 0i64;
    let mut started = false;
    for ch in haystack.chars() {
        if ch == cur {
            started = true;
            if let Some(next) = n_chars.next() {
                cur = next;
            } else {
                return Some((100 - gap_penalty).max(1));
            }
        } else if started {
            gap_penalty += 2;
        }
    }
    None
}

/// Computes closest "Did you mean...?" correction via bounded Levenshtein distance.
pub fn compute_did_you_mean(query: &str) -> Option<String> {
    let q = query.trim().to_ascii_lowercase();
    if q.len() < 3 {
        return None;
    }

    let mut candidates: Vec<&str> = Vec::new();
    for spec in global_registry() {
        candidates.push(spec.verb);
        for word in spec.verb.split_whitespace() {
            if word.len() >= 4 {
                candidates.push(word);
            }
        }
    }
    for &(intent, _) in INTENT_SYNONYMS {
        candidates.push(intent);
    }

    let mut best: Option<(&str, usize)> = None;
    let max_dist = if q.len() <= 5 { 2 } else { 3 };
    for cand in candidates {
        let cl = cand.to_ascii_lowercase();
        if cl == q {
            return None;
        }
        let d = levenshtein(&q, &cl);
        if d <= max_dist && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((cand, d));
        }
    }
    best.map(|(s, _)| s.to_string())
}

fn levenshtein(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    let mut dp = vec![vec![0usize; bv.len() + 1]; av.len() + 1];
    for (i, row) in dp.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=bv.len() {
        dp[0][j] = j;
    }
    for i in 1..=av.len() {
        for j in 1..=bv.len() {
            let cost = usize::from(av[i - 1] != bv[j - 1]);
            dp[i][j] = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
        }
    }
    dp[av.len()][bv.len()]
}

fn resolve_history_path() -> PathBuf {
    if let Ok(override_path) = std::env::var("HSB_SEARCH_HISTORY_PATH") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".hsb_search_history")
}

fn load_history(path: &PathBuf) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn save_history(path: &PathBuf, history: &[String]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    fs::write(path, format!("{}\n", history.join("\n")))
}
