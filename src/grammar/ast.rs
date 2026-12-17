//! Abstract Syntax Tree (`src/grammar/ast.rs`) for Hashbrowny (`.hsb`)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggFunc {
    Sum,
    Average,
    Minimum,
    Maximum,
    Count,
}

impl AggFunc {
    pub fn as_str(self) -> &'static str {
        match self {
            AggFunc::Sum => "sum",
            AggFunc::Average => "average",
            AggFunc::Minimum => "minimum",
            AggFunc::Maximum => "maximum",
            AggFunc::Count => "count",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub statements: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    /// `set x to 10`
    SetVar {
        name: String,
        value: Expr,
    },
    /// `set item 0 of arr to "val"` or `set key "k" in map to "val"` or `set obj[idx] to val`
    SetIndex {
        target: String,
        index: Expr,
        value: Expr,
    },
    /// `append "x" to items`
    AppendList {
        target: String,
        value: Expr,
    },
    /// `export PATH as "/usr/local/bin:{PATH}"`
    ExportEnv {
        name: String,
        value: Expr,
    },
    /// `load script "common.hsb"`
    LoadScript {
        path: Expr,
    },
    /// `load module "http-helpers"`
    LoadModule {
        name: Expr,
    },
    /// `set config key "app/theme" to "dark"`
    SetConfigKey {
        key: Expr,
        value: Expr,
    },
    /// `delete config key "app/theme"`
    DeleteConfigKey {
        key: Expr,
    },
    /// `if <cond> ... else if <cond> ... else ... end`
    If {
        branches: Vec<(Condition, Vec<Statement>)>,
        else_branch: Option<Vec<Statement>>,
    },
    /// `for each item in expr [with progress bar "label"] ... end` (or `for each k, v in map ... end`)
    ForEach {
        key_var: Option<String>,
        item_var: String,
        iterable: Expr,
        progress_label: Option<Expr>,
        body: Vec<Statement>,
    },
    /// `while <cond> ... end`
    While {
        condition: Condition,
        body: Vec<Statement>,
    },
    /// `repeat N times ... end`
    Repeat {
        count: Expr,
        body: Vec<Statement>,
    },
    /// `try ... on error [as err] ... end`
    TryCatch {
        try_body: Vec<Statement>,
        error_var: Option<String>,
        catch_body: Vec<Statement>,
    },
    /// `define [function] greet [with name, greeting] ... end`
    DefineFunction {
        name: String,
        params: Vec<String>,
        body: Vec<Statement>,
    },
    /// `on cancel or exit do ... end`
    OnSignal {
        events: Vec<TrapEvent>,
        body: Vec<Statement>,
    },
    /// `return [expr]`
    Return(Option<Expr>),
    /// `exit [with code expr]`
    Exit(Option<Expr>),
    Break,
    Continue,
    /// `ask [secret] "<prompt>" [default "<val>"] saving to <var>`
    AskPrompt {
        prompt: Expr,
        default: Option<Expr>,
        secret: bool,
        target_var: String,
    },
    /// `confirm "<prompt>" [default yes|no] saving to <var>`
    ConfirmPrompt {
        prompt: Expr,
        default_yes: bool,
        target_var: String,
    },
    /// `choose one from <list> [with prompt "<msg>"] saving to <var>`
    ChoosePrompt {
        options: Expr,
        prompt: Option<Expr>,
        target_var: String,
    },
    /// `with spinner "<msg>" run <pipeline>`
    WithSpinner {
        message: Expr,
        pipeline: Pipeline,
    },
    /// `test "<name>" do ... end`
    TestBlock {
        name: Expr,
        body: Vec<Statement>,
    },
    /// `assert <condition> [with message "<msg>"]`
    Assert {
        condition: Condition,
        message: Option<Expr>,
    },
    /// `listen [on port <N>] do ... end`
    ListenServer {
        port: Option<Expr>,
        routes: Vec<HttpRoute>,
    },
    /// `respond with text|json <expr>`
    HttpRespond {
        kind: HttpResponseKind,
        expr: Expr,
    },
    /// A chained command/pipeline execution (`cmd1 then cmd2 and if that succeeds cmd3 [in background]`)
    CommandChain(CommandChain),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpResponseKind {
    Text,
    Json,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HttpRoute {
    pub method: String,
    pub path: String,
    pub body_var: Option<String>,
    pub body: Vec<Statement>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrapEvent {
    Cancel, // SIGINT / SIGTERM
    Exit,   // Shell/script exit
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandChain {
    pub first: Pipeline,
    pub rest: Vec<(ChainOp, Pipeline)>,
    pub in_background: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainOp {
    /// `and if that succeeds` (`&&`)
    AndIfSucceeds,
    /// `or if that fails` (`||`)
    OrIfFails,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pipeline {
    /// Stages connected via `then` (`|`)
    pub stages: Vec<SingleCommand>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SingleCommand {
    pub kind: CommandKind,
    pub redirections: Vec<Redirection>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Redirection {
    /// `saving output to "out.txt"` (`>`)
    SaveOutput(Expr),
    /// `appending output to "out.txt"` (`>>`)
    AppendOutput(Expr),
    /// `saving errors to "err.txt"` (`2>`)
    SaveErrors(Expr),
    /// `appending errors to "err.txt"` (`2>>`)
    AppendErrors(Expr),
    /// `merging errors into output` (`2>&1`)
    MergeErrorsIntoOutput,
    /// `reading input from "in.txt"` (`<`)
    ReadInput(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum CountMode {
    Lines,
    Words,
    Bytes,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommandKind {
    /// `show <expr>` / `say <expr>` / `print <expr>`
    Show { values: Vec<Expr> },
    /// `find text <pattern> [in <source>] [ignoring case]`
    FindText {
        pattern: Expr,
        source: Option<Expr>,
        ignore_case: bool,
    },
    /// `sort lines [in reverse] [unique]`
    SortLines { reverse: bool, unique: bool },
    /// `unique lines`
    UniqueLines,
    /// `count [lines|words|bytes] [in <source>]`
    Count {
        mode: CountMode,
        source: Option<Expr>,
    },
    /// `read [file] <path>` / `show contents of <path>`
    ReadFile { path: Expr },
    /// `first <N> lines [of <source>]`
    FirstLines {
        count: Expr,
        source: Option<Expr>,
    },
    /// `last <N> lines [of <source>]`
    LastLines {
        count: Expr,
        source: Option<Expr>,
    },
    /// `replace text <old> with <new> [in <source>]`
    ReplaceText {
        pattern: Expr,
        replacement: Expr,
        source: Option<Expr>,
    },
    /// `list files [in <dir>] [matching <glob>]`
    ListFiles {
        directory: Option<Expr>,
        glob_pattern: Option<Expr>,
    },
    /// `change directory to <path>` / `go to <path>`
    ChangeDirectory { path: Option<Expr> },
    /// `show current directory`
    CurrentDirectory,
    /// `make directory <path>`
    MakeDirectory { path: Expr },
    /// `create file <path>`
    CreateFile { path: Expr },
    /// `remove <path>`
    RemovePath { path: Expr, recursive: bool },
    /// `copy <src> to <dst>`
    CopyPath { src: Expr, dst: Expr },
    /// `move <src> to <dst>`
    MovePath { src: Expr, dst: Expr },
    /// `wait <N> [seconds|milliseconds]`
    Wait { duration: Expr, milliseconds: bool },
    /// `jobs` / `list jobs`
    Jobs,
    /// `foreground [job <id>]` / `bring job <id> to foreground`
    Foreground { job_id: Option<Expr> },
    /// `background [job <id>]` / `resume job <id> in background`
    Background { job_id: Option<Expr> },
    /// `kill job <id>` / `stop job <id>`
    KillJob { job_id: Expr },
    /// OS Package Manager verbs
    PackageOp {
        action: PackageAction,
        target: Expr,
    },
    /// OS Service Manager verbs
    ServiceOp {
        action: ServiceAction,
        service: Expr,
    },
    /// Phase 2 Structured Object Pipeline & Universal Builder verbs:
    /// `get processes [where <field> <op> <val>]`
    GetProcesses {
        filter: Option<(String, CompareOp, Expr)>,
    },
    /// `where <field> <op> <val>`
    WhereFilter {
        field: String,
        op: CompareOp,
        value: Expr,
    },
    /// `select name, pid`
    SelectFields {
        fields: Vec<String>,
    },
    /// `sort by <field> [in reverse]`
    SortByField {
        field: String,
        reverse: bool,
    },
    /// `as json`
    FormatAsJson,
    /// `as table`
    FormatAsTable,
    /// `from json`
    ParseFromJson,
    /// `run powershell "<cmd>"`
    RunPowerShell {
        command: Expr,
    },
    /// `read config key "<path>"`
    ReadConfigKey {
        key: Expr,
    },
    /// `list config keys [under "<prefix>"]`
    ListConfigKeys {
        prefix: Option<Expr>,
    },
    /// `schedule "<script.hsb>" every <N> <unit> | at "<HH:MM>" [as "<name>"]`
    ScheduleTask {
        script: Expr,
        every: Option<(Expr, String)>,
        at_time: Option<Expr>,
        name: Option<Expr>,
    },
    /// `list scheduled tasks`
    ListScheduledTasks,
    /// `unschedule "<name>"`
    UnscheduleTask {
        name: Expr,
    },
    /// `copy <expr> to clipboard` (or piped `copy to clipboard`)
    CopyToClipboard {
        value: Option<Expr>,
    },
    /// `paste from clipboard`
    PasteClipboard,
    /// `show open ports`
    ShowOpenPorts,
    /// `stop process on port <N>`
    StopProcessOnPort {
        port: Expr,
    },
    /// `fetch json from "<url>"`
    FetchJson {
        url: Expr,
    },
    /// `download "<url>" to "<path>"`
    DownloadFile {
        url: Expr,
        dest: Expr,
    },
    /// `compress "<src>" to "<dest.zip|tar.gz>"`
    CompressArchive {
        src: Expr,
        dest: Expr,
    },
    /// `extract "<archive>" to "<dest>"`
    ExtractArchive {
        archive: Expr,
        dest: Expr,
    },
    /// `install module "<pkg>"` / `remove module "<pkg>"`
    ModuleOp {
        action: ModuleAction,
        target: Expr,
    },
    /// Phase 3 Cross-OS Desktop & macOS-Inspired Builders:
    /// `notify "<title>" with "<message>"`
    Notify {
        title: Expr,
        message: Expr,
    },
    /// `spotlight search "<query>" [in "<dir>"]`
    SpotlightSearch {
        query: Expr,
        directory: Option<Expr>,
    },
    /// `open app "<name>"`
    OpenApp {
        name: Expr,
    },
    /// `open url "<url>"`
    OpenUrl {
        url: Expr,
    },
    /// `keep awake for <N> [seconds|milliseconds|minutes]`
    KeepAwakeFor {
        duration: Expr,
        unit: String,
    },
    /// `keep awake while running "<cmd>"`
    KeepAwakeWhile {
        command: Expr,
    },
    /// v2 Universal Cross-OS Feature Matrix:
    /// `query json "<path>" in "<file>"`
    QueryStructured {
        query: Expr,
        path: Expr,
    },
    /// `set json "<path>" in "<file>" to <val>`
    SetStructured {
        query: Expr,
        path: Expr,
        value: Expr,
    },
    /// `get system info`
    GetSystemInfo,
    /// `get cpu usage`
    GetCpuUsage,
    /// `get memory usage`
    GetMemoryUsage,
    /// `get disk usage` / `get drives`
    GetDiskUsage,
    /// `link "<src>" to "<dest>"`
    LinkPath {
        src: Expr,
        dest: Expr,
    },
    /// `make "<file>" executable`
    MakeExecutable {
        path: Expr,
    },
    /// `add "<dir>" to user path`
    AddToUserPath {
        dir: Expr,
    },
    /// `remove "<dir>" from user path`
    RemoveFromUserPath {
        dir: Expr,
    },
    /// `list path entries`
    ListPathEntries,
    /// `log event "<msg>" [with level "info|warn|error"]`
    LogEvent {
        message: Expr,
        level: Option<Expr>,
    },
    /// `get event logs [where <field> <op> <val>]`
    GetEventLogs {
        filter: Option<(String, CompareOp, Expr)>,
    },
    /// `save secret "<key>" as "<val>"`
    SaveSecret {
        key: Expr,
        value: Expr,
    },
    /// `read secret "<key>"`
    ReadSecret {
        key: Expr,
    },
    /// `delete secret "<key>"`
    DeleteSecret {
        key: Expr,
    },
    /// `trash "<path>"`
    TrashPath {
        path: Expr,
    },
    /// `empty trash`
    EmptyTrash,
    /// `preview "<file>" [with native]`
    PreviewFile {
        path: Expr,
        native: bool,
    },
    /// `run wasm "<path>" [args...]`
    RunWasm {
        path: Expr,
        args: Vec<Expr>,
    },
    /// v3 Pure-English Terminal Dictionary:
    /// `show details for "<path>"`
    ShowDetails {
        path: Expr,
    },
    /// `compare files "<path1>" and "<path2>"`
    CompareFiles {
        left: Expr,
        right: Expr,
    },
    /// `change permissions of "<path>" to "<mode_words>"`
    ChangePermissions {
        path: Expr,
        mode: Expr,
    },
    /// `change owner of "<path>" to "<user>"`
    ChangeOwner {
        path: Expr,
        owner: Expr,
    },
    /// `find files named "<pattern>" [in "<dir>"]`
    FindFilesNamed {
        pattern: Expr,
        directory: Option<Expr>,
    },
    /// `show folder size of "<dir>"`
    ShowFolderSize {
        path: Expr,
    },
    /// `reverse lines`
    ReverseLines,
    /// `number lines`
    NumberLines,
    /// `convert to uppercase` / `convert to lowercase`
    ConvertCase {
        uppercase: bool,
    },
    /// `split by "<delim>" taking column <N>`
    SplitColumn {
        delimiter: Expr,
        column: Expr,
    },
    /// `join lines with "<sep>"`
    JoinLines {
        separator: Expr,
    },
    /// `check connection to "<host>" [count <N>]`
    CheckConnection {
        host: Expr,
        count: Option<Expr>,
    },
    /// `trace route to "<host>"`
    TraceRoute {
        host: Expr,
    },
    /// `lookup domain "<domain>"`
    LookupDomain {
        domain: Expr,
    },
    /// `show network interfaces`
    ShowNetworkInterfaces,
    /// `test port <N> on "<host>"`
    TestPort {
        port: Expr,
        host: Expr,
    },
    /// `show current user`
    ShowCurrentUser,
    /// `show system uptime`
    ShowSystemUptime,
    /// `show kernel version`
    ShowKernelVersion,
    /// `set hostname to "<name>"`
    SetHostname {
        name: Expr,
    },
    /// `how do i "<query>"`
    HowDoI {
        query: Expr,
    },
    /// v3 Spreadsheets & SQLite Databases:
    /// `read spreadsheet "<file.csv>"`
    ReadSpreadsheet {
        path: Expr,
    },
    /// `save as spreadsheet "<file.csv>"`
    SaveSpreadsheet {
        path: Expr,
    },
    /// `read json lines "<file.jsonl>"`
    ReadJsonLines {
        path: Expr,
    },
    /// `save as json lines "<file.jsonl>"`
    SaveJsonLines {
        path: Expr,
    },
    /// `group by <field>`
    GroupByField {
        field: String,
    },
    /// `calculate <sum|average|minimum|maximum|count> of <field> [grouped by <field>]`
    CalculateAgg {
        func: AggFunc,
        field: String,
        group_by: Option<String>,
    },
    /// `create table "<table>" in database "<db>" with columns ...`
    DbCreateTable {
        table: Expr,
        db_path: Expr,
        columns: Vec<String>,
    },
    /// `insert row <map> into database "<db>" table "<table>"`
    DbInsertRow {
        row: Expr,
        db_path: Expr,
        table: Expr,
    },
    /// `get rows from database "<db>" table "<table>"`
    DbGetRows {
        db_path: Expr,
        table: Expr,
    },
    /// `update rows in database "<db>" table "<table>" setting <col> to <val> [where ...]`
    DbUpdateRows {
        db_path: Expr,
        table: Expr,
        column: String,
        value: Expr,
        filter: Option<(String, CompareOp, Expr)>,
    },
    /// `delete rows from database "<db>" table "<table>" [where ...]`
    DbDeleteRows {
        db_path: Expr,
        table: Expr,
        filter: Option<(String, CompareOp, Expr)>,
    },
    /// v3 Git, Containers, Remote Servers & Watcher:
    /// `show repository status`
    GitStatus,
    /// `save all changes with message "<msg>"`
    GitSaveAll {
        message: Expr,
    },
    /// `upload changes`
    GitUpload,
    /// `download latest changes`
    GitDownload,
    /// `create branch "<name>"`
    GitCreateBranch {
        name: Expr,
    },
    /// `switch to branch "<name>"`
    GitSwitchBranch {
        name: Expr,
    },
    /// `show commit history [last <N>]`
    GitHistory {
        limit: Option<Expr>,
    },
    /// `list running containers` / `list all containers`
    ListContainers {
        all: bool,
    },
    /// `start container "<name>"`
    StartContainer {
        name: Expr,
    },
    /// `stop container "<name>"`
    StopContainer {
        name: Expr,
    },
    /// `show logs for container "<name>"`
    ContainerLogs {
        name: Expr,
    },
    /// `list container images`
    ListContainerImages,
    /// `on remote server "<user@host>" [port <N>] [using key "<path>"] run "<cmd>"`
    RemoteRun {
        host: Expr,
        port: Option<Expr>,
        key: Option<Expr>,
        command: Expr,
    },
    /// `on all servers in <list> [port <N>] [using key "<path>"] run "<cmd>"`
    RemoteFleetRun {
        hosts: Expr,
        port: Option<Expr>,
        key: Option<Expr>,
        command: Expr,
    },
    /// `send "<local>" to remote server "<host>" at "<remote>"`
    RemoteSend {
        local: Expr,
        host: Expr,
        remote_path: Expr,
        port: Option<Expr>,
        key: Option<Expr>,
    },
    /// `fetch "<remote>" from remote server "<host>" to "<local>"`
    RemoteFetch {
        remote_path: Expr,
        host: Expr,
        local: Expr,
        port: Option<Expr>,
        key: Option<Expr>,
    },
    /// `watch folder "<dir>" [matching "<glob>"] and whenever files change run "<cmd>"`
    WatchFolder {
        dir: Expr,
        pattern: Option<Expr>,
        command: Expr,
    },
    /// v3 Crypto:
    /// `hash file "<path>" with sha256`
    HashFile {
        path: Expr,
    },
    /// `hash text "<str>" with sha256`
    HashText {
        text: Expr,
    },
    /// `generate secret [length <N>]`
    GenerateSecret {
        length: Option<Expr>,
    },
    /// v5 Smart Project Autopilot & Auto-Port 5000:
    /// `list projects [in "<dir>"]`
    ListProjects {
        directory: Option<Expr>,
    },
    /// `open project ["<name_or_path>"]`
    OpenProject {
        target: Option<Expr>,
    },
    /// `start project [on port <N>]`
    StartProject {
        port: Option<Expr>,
    },
    /// `clean project`
    CleanProject,
    /// `count code lines [in "<dir>"]`
    CountCodeLines {
        directory: Option<Expr>,
    },
    /// `generate gitignore for "<stack>"`
    GenerateGitignore {
        stack: Expr,
    },
    /// `generate readme for "<project_name>"`
    GenerateReadme {
        project_name: Expr,
    },
    /// `watch and test [in "<dir>"]`
    WatchAndTest {
        directory: Option<Expr>,
    },
    /// v5 HTTP Static Server:
    /// `serve folder "<dir>" [on port <N>]`
    ServeFolder {
        dir: Expr,
        port: Option<Expr>,
    },
    /// v5 Content-Addressed Snapshots:
    /// `snapshot folder "<dir>" as "<name>"`
    SnapshotFolder {
        dir: Expr,
        name: Expr,
    },
    /// `restore snapshot "<name>" to "<dir>"`
    RestoreSnapshot {
        name: Expr,
        target_dir: Expr,
    },
    /// `list snapshots`
    ListSnapshots,
    /// `delete snapshot "<name>"`
    DeleteSnapshot {
        name: Expr,
    },
    /// v5 Zero-Symbol English Patterns:
    /// `extract pattern "<english_pattern>" [as "<field>"] [from "<file>"]`
    ExtractPattern {
        pattern: Expr,
        field: Option<Expr>,
        source: Option<Expr>,
    },
    /// `keep lines matching pattern "<english_pattern>"`
    KeepLinesMatchingPattern {
        pattern: Expr,
    },
    /// `replace pattern "<english_pattern>" with "<replacement>"`
    ReplacePattern {
        pattern: Expr,
        replacement: Expr,
    },
    /// v5 System Doctor, Error Fix & Live Monitor:
    /// `run system doctor` / `repair system setup`
    RunDoctor {
        fix: bool,
    },
    /// `fix last error`
    FixLastError,
    /// `monitor "<hsb_pipeline>" [every <N> seconds]`
    MonitorPipeline {
        pipeline_cmd: Expr,
        interval_secs: Option<Expr>,
    },
    /// v5 Complete Pure-English Power-User Suite:
    /// `benchmark "<cmd_or_hsb>" [repeat <N> times]`
    Benchmark {
        command: Expr,
        repeat: Option<Expr>,
    },
    /// `load test url "<url>" [requests <N>] [concurrency <C>]`
    LoadTestUrl {
        url: Expr,
        requests: Option<Expr>,
        concurrency: Option<Expr>,
    },
    /// `encode "<text>" as base64|hex|url`
    EncodeText {
        text: Expr,
        format: String,
    },
    /// `decode "<text>" from base64|hex|url`
    DecodeText {
        text: Expr,
        format: String,
    },
    /// `generate uuid`
    GenerateUuid,
    /// `show current timestamp`
    ShowTimestamp,
    /// `sleep for <N> seconds|milliseconds`
    SleepFor {
        amount: Expr,
        unit: String,
    },
    /// `convert <N> <from_unit> to <to_unit>`
    ConvertUnits {
        amount: Expr,
        from_unit: String,
        to_unit: String,
    },
    /// `show local ip`
    ShowLocalIp,
    /// `show public ip`
    ShowPublicIp,
    /// `wake device "<mac_address>"`
    WakeDevice {
        mac: Expr,
    },
    /// `bookmark folder "<dir>" as "<alias>"`
    BookmarkFolder {
        dir: Expr,
        alias: Expr,
    },
    /// `jump to "<alias>"`
    JumpToBookmark {
        alias: Expr,
    },
    /// `list bookmarks`
    ListBookmarks,
    /// `save note "<text>" [tagged "<tag>"]`
    SaveNote {
        text: Expr,
        tag: Option<Expr>,
    },
    /// `list notes [tagged "<tag>"]`
    ListNotes {
        tag: Option<Expr>,
    },
    /// `search notes for "<query>"`
    SearchNotes {
        query: Expr,
    },
    /// v6 Docker, Podman & Compose Autopilot:
    /// `install "<image>" with docker and launch [on port <N>] [named "<name>"] [in background]`
    DockerInstallAndLaunch {
        image: Expr,
        port: Option<Expr>,
        name: Option<Expr>,
        detached: bool,
    },
    /// `run image "<image>" [on port <host>[:<container>]] [named "<name>"] [with volume "..."] [with env "..."] [in background]`
    DockerRunImage {
        image: Expr,
        port_mapping: Option<Expr>,
        name: Option<Expr>,
        volumes: Vec<Expr>,
        envs: Vec<Expr>,
        detached: bool,
    },
    /// `containerize project [on port <N>] [named "<image_tag>"]`
    ContainerizeProject {
        port: Option<Expr>,
        tag: Option<Expr>,
    },
    /// `build image "<tag>" [from "<dir>"]`
    DockerBuildImage {
        tag: Expr,
        dir: Option<Expr>,
    },
    /// `pull image "<image>"`
    DockerPullImage {
        image: Expr,
    },
    /// `push image "<image>"`
    DockerPushImage {
        image: Expr,
    },
    /// `restart container "<name>"`
    DockerRestartContainer {
        name: Expr,
    },
    /// `remove container "<name>" [force]`
    DockerRemoveContainer {
        name: Expr,
        force: bool,
    },
    /// `remove image "<image>"`
    DockerRemoveImage {
        image: Expr,
    },
    /// `prune unused containers and images`
    DockerPrune,
    /// `execute "<cmd>" inside container "<name>"`
    DockerExec {
        command: Expr,
        container: Expr,
    },
    /// `show container stats`
    ShowContainerStats,
    /// `start stack [from "<file>"]`
    ComposeStart {
        file: Option<Expr>,
    },
    /// `stop stack [from "<file>"]`
    ComposeStop {
        file: Option<Expr>,
    },
    /// `restart stack [from "<file>"]`
    ComposeRestart {
        file: Option<Expr>,
    },
    /// `show stack logs [for "<service>"] [last <N> lines]`
    ComposeLogs {
        service: Option<Expr>,
        tail: Option<Expr>,
    },
    /// `scale service "<service>" to <N> instances`
    ComposeScale {
        service: Expr,
        replicas: Expr,
    },
    /// `generate stack file for <service_list> [saving to "<file>"]`
    ComposeGenerate {
        services: Expr,
        output_file: Option<Expr>,
    },
    /// v6 Kubernetes, Healthchecks & Deployment Pipelines:
    /// `list cluster pods [in namespace "<ns>"]`
    K8sListPods {
        namespace: Option<Expr>,
    },
    /// `list cluster services [in namespace "<ns>"]`
    K8sListServices {
        namespace: Option<Expr>,
    },
    /// `deploy manifest "<file.yaml>" [in namespace "<ns>"]`
    K8sDeployManifest {
        file: Expr,
        namespace: Option<Expr>,
    },
    /// `scale deployment "<name>" to <N> replicas [in namespace "<ns>"]`
    K8sScaleDeployment {
        name: Expr,
        replicas: Expr,
        namespace: Option<Expr>,
    },
    /// `show logs for pod "<name>" [in namespace "<ns>"] [last <N> lines]`
    K8sPodLogs {
        name: Expr,
        namespace: Option<Expr>,
        tail: Option<Expr>,
    },
    /// `forward port <local> to pod "<name>" port <remote> [in namespace "<ns>"]`
    K8sPortForward {
        local_port: Expr,
        pod: Expr,
        remote_port: Expr,
        namespace: Option<Expr>,
    },
    /// `switch cluster context to "<ctx>"`
    K8sSwitchContext {
        context: Expr,
    },
    /// `show current cluster context`
    K8sCurrentContext,
    /// `wait until url "<url>" responds [with status <N>] [timeout <N> seconds]`
    WaitUntilUrl {
        url: Expr,
        expected_status: Option<Expr>,
        timeout_secs: Option<Expr>,
    },
    /// `deploy project to server "<user@host>" [on port <N>] [named "<app_name>"]`
    DeployProjectToServer {
        server: Expr,
        port: Option<Expr>,
        app_name: Option<Expr>,
    },
    /// `generate github workflow for "<stack>"`
    GenerateGithubWorkflow {
        stack: Expr,
    },
    /// v6 Universal Omni-Terminal Encyclopedia:
    ShowBlockDevices,
    ShowUsbDevices,
    ShowPciDevices,
    ShowKernelLogs,
    ShowLoadedModules,
    ShowBatteryStatus,
    ShowRoutingTable,
    ShowArpTable,
    ShowActiveConnections,
    FlushDnsCache,
    ShowWifiPassword {
        ssid: Expr,
    },
    CreateEmptyFile {
        path: Expr,
    },
    CreateTempFile,
    CreateTempFolder,
    ResolveFullPath {
        path: Expr,
    },
    ShowFileType {
        path: Expr,
    },
    ShowOpenFiles {
        pid: Option<Expr>,
    },
    ShowEnvironmentVariables,
    FindCommand {
        name: Expr,
    },
    ShowInstalledApps,
    ShowCalendar,
    ShowDateTime,
    TakeScreenshot {
        path: Expr,
    },
    LockScreen,
    /// v6 Pure-Rust QR Generator, Weather & Media Extras:
    GenerateQrCode {
        text: Expr,
        save_path: Option<Expr>,
    },
    ShowWeather {
        city: Expr,
    },
    ConvertMedia {
        src: Expr,
        dest: Expr,
    },
    /// v7 Interactive 3-in-1 TUI Suite Launchers
    OpenCheatsheet,
    OpenFileExplorer,
    OpenMissionControl,
    /// Explicit user function call: `call <name> [with a, b]`
    CallFunction {
        name: String,
        args: Vec<Expr>,
    },
    /// Explicit shell/command runner: `run "ls -la"` or `run git with "status"`
    /// OR bare external binary / user function invocation (`git status`, `nvim file.rs`)
    External {
        program: Expr,
        args: Vec<Expr>,
        /// True when given as `run "cmd arg1 arg2"` single command string
        shell_string: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageAction {
    Install,
    Remove,
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Status,
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleAction {
    Install,
    Remove,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    Compare {
        left: Expr,
        op: CompareOp,
        right: Expr,
    },
    PathExists {
        kind: PathCheckKind,
        path: Expr,
    },
    Not(Box<Condition>),
    And(Box<Condition>, Box<Condition>),
    Or(Box<Condition>, Box<Condition>),
    Truthy(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathCheckKind {
    Any,
    File,
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    NotEq,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    StartsWith,
    EndsWith,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// Double-quoted string supporting `{var}` interpolation and brace expansion
    InterpolatedString(String),
    /// Single-quoted raw literal string (no interpolation)
    RawString(String),
    /// Unquoted path/word token (e.g. `**/*.rs`, `Cargo.toml`, `-la`, `file_{1..3}.txt`)
    BareWord(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Null,
    Var(String),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    /// `item <idx> of <target>` / `key <k> of <target>` / `<target>[<idx>]`
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    /// `length of <expr>`
    LengthOf(Box<Expr>),
    /// `files matching "**/*.rs"` [in <dir>]
    GlobFiles {
        pattern: Box<Expr>,
        base_dir: Option<Box<Expr>>,
    },
    /// `output of running "..."` or `output of <pipeline>`
    CommandOutput(Box<Pipeline>),
    /// `read config key "<path>"`
    ReadConfigKey(Box<Expr>),
    /// `query json "<path>" in "<file>"`
    QueryStructured {
        query: Box<Expr>,
        path: Box<Expr>,
    },
    /// `read secret "<key>"`
    ReadSecret(Box<Expr>),
    /// `hash file "<path>" [with sha256]`
    HashFile(Box<Expr>),
    /// `hash text "<str>" [with sha256]`
    HashText(Box<Expr>),
    /// `generate secret [length <N>]`
    GenerateSecret(Option<Box<Expr>>),
    /// `paste from clipboard`
    PasteClipboard,
    /// `fetch json from "<url>"`
    FetchJson(Box<Expr>),
    /// `last exit code`
    LastExitCode,
    Binary {
        left: Box<Expr>,
        op: BinaryOp,
        right: Box<Expr>,
    },
}

/// Extracts a static string literal from simple constant expressions.
pub fn expr_literal_string(expr: &Expr) -> Option<String> {
    match expr {
        Expr::InterpolatedString(s) | Expr::RawString(s) | Expr::BareWord(s) | Expr::Var(s) => {
            Some(s.clone())
        }
        _ => None,
    }
}
