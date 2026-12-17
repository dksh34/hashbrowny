//! Reverse Shell Translator & Script Importer (`src/compiler/importer.rs`)
//!
//! Deterministically converts Bash, Zsh, and PowerShell commands/scripts into
//! idiomatic pure-English Hashbrowny (`.hsb`) syntax, wrapping any unrecognized
//! custom invocations cleanly in `run "..."`.

/// Translates a single shell command / pipeline / assignment line into pure English.
pub fn translate_command(line: &str) -> String {
    let is_pwsh = looks_like_powershell(line);
    import_script(line, is_pwsh).trim().to_string()
}

/// Imports an entire Bash, Zsh, or PowerShell script into idiomatic `.hsb` source.
pub fn import_script(source: &str, is_pwsh: bool) -> String {
    let mut out = Vec::new();
    let mut indent = 0usize;

    for raw_line in source.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("#!") || trimmed == "set -e" || trimmed == "set -euo pipefail" {
            continue;
        }
        if trimmed.starts_with('#') {
            out.push(format!("{}{}", "    ".repeat(indent), trimmed));
            continue;
        }

        // Handle block closers
        if trimmed == "fi" || trimmed == "done" || trimmed == "}" {
            indent = indent.saturating_sub(1);
            out.push(format!("{}end", "    ".repeat(indent)));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("elif ")
            .or_else(|| trimmed.strip_prefix("} elseif "))
        {
            indent = indent.saturating_sub(1);
            let cond = rest
                .trim()
                .trim_end_matches('{')
                .trim()
                .trim_end_matches("then")
                .trim()
                .trim_end_matches(';')
                .trim();
            out.push(format!(
                "{}else if {} then",
                "    ".repeat(indent),
                translate_condition(cond)
            ));
            indent += 1;
            continue;
        }
        if trimmed == "else" || trimmed == "} else {" || trimmed == "else {" {
            indent = indent.saturating_sub(1);
            out.push(format!("{}else", "    ".repeat(indent)));
            indent += 1;
            continue;
        }

        // Handle `if ...`
        if let Some(rest) = trimmed.strip_prefix("if ") {
            let cond = rest
                .trim()
                .trim_end_matches('{')
                .trim()
                .trim_end_matches("then")
                .trim()
                .trim_end_matches(';')
                .trim();
            out.push(format!(
                "{}if {} then",
                "    ".repeat(indent),
                translate_condition(cond)
            ));
            indent += 1;
            continue;
        }

        // Handle `foreach ($x in items) {` or `for x in a b; do`
        if let Some(rest) = trimmed.strip_prefix("foreach ") {
            let inner = rest
                .trim_end_matches('{')
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')');
            if let Some((var, iter)) = inner.split_once(" in ") {
                let v = var.trim().trim_start_matches('$');
                out.push(format!(
                    "{}for each {} in {} do",
                    "    ".repeat(indent),
                    v,
                    translate_expr(iter.trim(), true)
                ));
                indent += 1;
                continue;
            }
        }
        if let Some(rest) = trimmed.strip_prefix("for ") {
            let body_hdr = rest.trim_end_matches("do").trim_end_matches(';').trim();
            if let Some((var, iter)) = body_hdr.split_once(" in ") {
                let v = var.trim();
                let items: Vec<String> = split_shell_words(iter)
                    .into_iter()
                    .map(|w| quote_hsb(&convert_var_interp(&w)))
                    .collect();
                out.push(format!(
                    "{}for each {} in [{}] do",
                    "    ".repeat(indent),
                    v,
                    items.join(", ")
                ));
                indent += 1;
                continue;
            }
        }

        // Single-line statement translation
        let translated = translate_statement_line(trimmed, is_pwsh);
        out.push(format!("{}{}", "    ".repeat(indent), translated));
    }

    while indent > 0 {
        indent -= 1;
        out.push(format!("{}end", "    ".repeat(indent)));
    }

    if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    }
}

fn looks_like_powershell(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("get-process")
        || lower.contains("where-object")
        || lower.contains("select-object")
        || lower.contains("sort-object")
        || lower.contains("write-output")
        || lower.contains("get-content")
        || lower.contains("new-item")
        || lower.contains("remove-item")
        || lower.contains("copy-item")
        || lower.contains("move-item")
        || lower.contains("$env:")
        || line.trim_start().starts_with('$')
}

fn translate_statement_line(line: &str, is_pwsh: bool) -> String {
    // Export environment variable: `export FOO="bar"` or `$env:FOO = "bar"`
    if let Some(rest) = line.strip_prefix("export ") {
        if let Some((k, v)) = rest.split_once('=') {
            return format!(
                "export {} as {}",
                k.trim(),
                translate_expr(v.trim(), is_pwsh)
            );
        }
    }
    if let Some(rest) = line.strip_prefix("$env:") {
        if let Some((k, v)) = rest.split_once('=') {
            return format!(
                "export {} as {}",
                k.trim(),
                translate_expr(v.trim(), true)
            );
        }
    }

    // PowerShell assignment: `$x = 10`
    if is_pwsh && line.starts_with('$') {
        if let Some((lhs, rhs)) = line.split_once('=') {
            let var_name = lhs.trim().trim_start_matches('$').trim();
            if !var_name.contains(' ') {
                return format!("set {} to {}", var_name, translate_expr(rhs.trim(), true));
            }
        }
    }

    // POSIX assignment: `x=10` (no spaces before `=`)
    if let Some((lhs, rhs)) = line.split_once('=') {
        let name = lhs.trim();
        if !name.is_empty()
            && !name.contains(' ')
            && !name.contains('\"')
            && !name.contains('\'')
            && !lhs.ends_with(['!', '<', '>'])
            && !rhs.starts_with('=')
        {
            return format!("set {} to {}", name, translate_expr(rhs.trim(), is_pwsh));
        }
    }

    // Chain splitting (`&&`, `||`, `&`)
    let mut trimmed = line.trim().to_string();
    let in_background = if trimmed.ends_with(" &") {
        trimmed = trimmed[..trimmed.len() - 2].trim().to_string();
        true
    } else {
        false
    };

    let chain_parts = split_chain_ops(&trimmed);
    let mut rendered = String::new();
    for (idx, (op_opt, segment)) in chain_parts.iter().enumerate() {
        if idx > 0 {
            if let Some(op) = op_opt {
                rendered.push_str(op);
            }
        }
        rendered.push_str(&translate_pipeline(segment, is_pwsh));
    }
    if in_background {
        rendered.push_str(" in background");
    }
    rendered
}

fn translate_pipeline(pipe: &str, is_pwsh: bool) -> String {
    let stages = split_outside_quotes(pipe, '|');
    stages
        .into_iter()
        .map(|s| translate_single_command(s.trim(), is_pwsh))
        .collect::<Vec<_>>()
        .join(" then ")
}

fn translate_single_command(raw: &str, is_pwsh: bool) -> String {
    let (cmd_part, redirs) = extract_redirections(raw);
    let words = split_shell_words(&cmd_part);
    if words.is_empty() {
        return format!("run {}", quote_hsb(raw));
    }

    let head = words[0].as_str();
    let lower = head.to_ascii_lowercase();
    let mut translated = match lower.as_str() {
        "echo" | "printf" | "write-output" => {
            let msg = words[1..].join(" ");
            format!("show {}", quote_hsb(&convert_var_interp(&msg)))
        }
        "cat" | "get-content" if words.len() >= 2 => {
            format!("read file {}", quote_hsb(&words[1]))
        }
        "grep" => translate_grep(&words[1..]),
        "select-string" => translate_select_string(&words[1..]),
        "sort" => translate_sort(&words[1..]),
        "sort-object" => translate_sort_object(&words[1..]),
        "uniq" => "remove duplicate lines".to_string(),
        "tac" => "reverse lines".to_string(),
        "nl" => "number lines".to_string(),
        "head" => translate_head_tail("first", &words[1..]),
        "tail" => translate_head_tail("last", &words[1..]),
        "wc" => translate_wc(&words[1..]),
        "cut" => translate_cut(&words[1..]),
        "awk" => translate_awk(&words[1..], raw),
        "sed" => translate_sed(&words[1..], raw),
        "find" => translate_find(&words[1..], raw),
        "mkdir" => {
            let target = words.iter().skip(1).find(|w| !w.starts_with('-'));
            match target {
                Some(t) => format!("make directory {}", quote_hsb(&convert_var_interp(t))),
                None => format!("run {}", quote_hsb(raw)),
            }
        }
        "new-item" => translate_new_item(&words[1..], raw),
        "rm" | "remove-item" => translate_rm(&words[1..]),
        "cp" | "copy-item" => translate_cp_mv("copy", &words[1..], raw),
        "mv" | "move-item" => translate_cp_mv("move", &words[1..], raw),
        "chmod" => translate_chmod(&words[1..], raw),
        "curl" => translate_curl(&words[1..], raw),
        "tar" => translate_tar(&words[1..], raw),
        "zip" => translate_zip(&words[1..], raw),
        "unzip" => translate_unzip(&words[1..], raw),
        "ps" | "get-process" => "get processes".to_string(),
        "where-object" => translate_where_object(raw),
        "select-object" => translate_select_object(&words[1..], raw),
        "pwd" | "get-location" => "show current directory".to_string(),
        "whoami" => "show current user".to_string(),
        "uname" => "show kernel version".to_string(),
        "kill" => format!("run {}", quote_hsb(cmd_part.trim())),
        _ => {
            let _ = is_pwsh;
            format!("run {}", quote_hsb(cmd_part.trim()))
        }
    };

    for r in redirs {
        translated.push(' ');
        translated.push_str(&r);
    }
    translated
}

fn translate_grep(args: &[String]) -> String {
    let mut ignore_case = false;
    let mut positional = Vec::new();
    for a in args {
        if a.starts_with('-') {
            if a.contains('i') {
                ignore_case = true;
            }
        } else {
            positional.push(a.clone());
        }
    }
    let Some(pat) = positional.first() else {
        return "find text \"\"".to_string();
    };
    let mut out = format!("find text {}", quote_hsb(&convert_var_interp(pat)));
    if let Some(src) = positional.get(1) {
        out.push_str(&format!(" in {}", quote_hsb(&convert_var_interp(src))));
    }
    if ignore_case {
        out.push_str(" ignoring case");
    }
    out
}

fn translate_select_string(args: &[String]) -> String {
    let mut pat = String::new();
    let mut path = None;
    let mut ignore_case = true;
    let mut i = 0;
    while i < args.len() {
        let lower = args[i].to_ascii_lowercase();
        if lower == "-pattern" && i + 1 < args.len() {
            pat = args[i + 1].clone();
            i += 2;
        } else if lower == "-path" && i + 1 < args.len() {
            path = Some(args[i + 1].clone());
            i += 2;
        } else if lower.starts_with("-casesensitive") {
            ignore_case = lower.contains("false");
            i += 1;
        } else {
            if pat.is_empty() {
                pat = args[i].clone();
            }
            i += 1;
        }
    }
    let mut out = format!("find text {}", quote_hsb(&pat));
    if let Some(p) = path {
        out.push_str(&format!(" in {}", quote_hsb(&p)));
    }
    if ignore_case {
        out.push_str(" ignoring case");
    }
    out
}

fn translate_sort(args: &[String]) -> String {
    let mut reverse = false;
    let mut unique = false;
    for a in args {
        if a.starts_with('-') {
            if a.contains('r') {
                reverse = true;
            }
            if a.contains('u') {
                unique = true;
            }
        }
    }
    let mut out = "sort lines".to_string();
    if reverse {
        out.push_str(" in reverse");
    }
    if unique {
        out.push_str(" unique");
    }
    out
}

fn translate_sort_object(args: &[String]) -> String {
    let mut field = None;
    let mut desc = false;
    let mut unique = false;
    for a in args {
        let l = a.to_ascii_lowercase();
        if l == "-descending" {
            desc = true;
        } else if l == "-unique" {
            unique = true;
        } else if !a.starts_with('-') && field.is_none() {
            field = Some(a.clone());
        }
    }
    match field {
        Some(f) => {
            if desc {
                format!("sort by {} in reverse", f)
            } else {
                format!("sort by {}", f)
            }
        }
        None => {
            let mut s = "sort lines".to_string();
            if desc {
                s.push_str(" in reverse");
            }
            if unique {
                s.push_str(" unique");
            }
            s
        }
    }
}

fn translate_head_tail(verb: &str, args: &[String]) -> String {
    let mut count = "10".to_string();
    let mut source = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-n" && i + 1 < args.len() {
            count = args[i + 1].clone();
            i += 2;
        } else if let Some(rest) = args[i].strip_prefix('-') {
            if rest.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty() {
                count = rest.to_string();
            }
            i += 1;
        } else {
            source = Some(args[i].clone());
            i += 1;
        }
    }
    match source {
        Some(s) => format!("{} {} lines of {}", verb, count, quote_hsb(&s)),
        None => format!("{} {} lines", verb, count),
    }
}

fn translate_wc(args: &[String]) -> String {
    let mut mode = "lines";
    let mut source = None;
    for a in args {
        match a.as_str() {
            "-w" => mode = "words",
            "-c" | "-m" => mode = "bytes",
            "-l" => mode = "lines",
            s if !s.starts_with('-') => source = Some(s.to_string()),
            _ => {}
        }
    }
    match source {
        Some(s) => format!("count {} in {}", mode, quote_hsb(&s)),
        None => format!("count {}", mode),
    }
}

fn translate_cut(args: &[String]) -> String {
    let mut delim = "\t".to_string();
    let mut col = "1".to_string();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-d" && i + 1 < args.len() {
            delim = args[i + 1].clone();
            i += 2;
        } else if let Some(rest) = args[i].strip_prefix("-d") {
            delim = rest.to_string();
            i += 1;
        } else if args[i] == "-f" && i + 1 < args.len() {
            col = args[i + 1]
                .split(',')
                .next()
                .unwrap_or("1")
                .to_string();
            i += 2;
        } else if let Some(rest) = args[i].strip_prefix("-f") {
            col = rest.split(',').next().unwrap_or("1").to_string();
            i += 1;
        } else {
            i += 1;
        }
    }
    format!("split by {} taking column {}", quote_hsb(&delim), col)
}

fn translate_awk(args: &[String], raw: &str) -> String {
    let mut delim = " ".to_string();
    let mut prog = String::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-F" && i + 1 < args.len() {
            delim = args[i + 1].clone();
            i += 2;
        } else if let Some(rest) = args[i].strip_prefix("-F") {
            delim = rest.to_string();
            i += 1;
        } else if prog.is_empty() {
            prog = args[i].clone();
            i += 1;
        } else {
            i += 1;
        }
    }
    if let Some(pos) = prog.find('$') {
        let digits: String = prog[pos + 1..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return format!("split by {} taking column {}", quote_hsb(&delim), digits);
        }
    }
    format!("run {}", quote_hsb(raw))
}

fn translate_sed(args: &[String], raw: &str) -> String {
    let mut expr = None;
    let mut file = None;
    for a in args {
        if a == "-i" || a == "-e" || a == "-E" || a == "-r" {
            continue;
        }
        if expr.is_none() {
            expr = Some(a.clone());
        } else if file.is_none() {
            file = Some(a.clone());
        }
    }
    if let Some(e) = expr {
        if let Some(rest) = e.strip_prefix("s/") {
            let parts: Vec<&str> = rest.split('/').collect();
            if parts.len() >= 2 {
                let mut out = format!(
                    "replace text {} with {}",
                    quote_hsb(parts[0]),
                    quote_hsb(parts[1])
                );
                if let Some(f) = file {
                    out.push_str(&format!(" in {}", quote_hsb(&f)));
                }
                return out;
            }
        }
    }
    format!("run {}", quote_hsb(raw))
}

fn translate_find(args: &[String], raw: &str) -> String {
    let dir = args
        .first()
        .filter(|w| !w.starts_with('-'))
        .cloned()
        .unwrap_or_else(|| ".".to_string());
    let mut name_pat = None;
    for i in 0..args.len() {
        if (args[i] == "-name" || args[i] == "-iname") && i + 1 < args.len() {
            name_pat = Some(args[i + 1].clone());
        }
    }
    match name_pat {
        Some(pat) => format!("find files named {} in {}", quote_hsb(&pat), quote_hsb(&dir)),
        None => format!("run {}", quote_hsb(raw)),
    }
}

fn translate_new_item(args: &[String], raw: &str) -> String {
    let mut is_dir = false;
    let mut path = None;
    let mut i = 0;
    while i < args.len() {
        let l = args[i].to_ascii_lowercase();
        if l == "-itemtype" && i + 1 < args.len() {
            is_dir = args[i + 1].eq_ignore_ascii_case("directory");
            i += 2;
        } else if l == "-path" && i + 1 < args.len() {
            path = Some(args[i + 1].clone());
            i += 2;
        } else if !args[i].starts_with('-') && path.is_none() {
            path = Some(args[i].clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    match path {
        Some(p) if is_dir => format!("make directory {}", quote_hsb(&p)),
        Some(p) => format!("create file {}", quote_hsb(&p)),
        None => format!("run {}", quote_hsb(raw)),
    }
}

fn translate_rm(args: &[String]) -> String {
    let mut recursive = false;
    let mut target = None;
    let mut i = 0;
    while i < args.len() {
        let l = args[i].to_ascii_lowercase();
        if l == "-recurse" || (l.starts_with('-') && l.contains('r')) {
            recursive = true;
            i += 1;
        } else if l == "-path" && i + 1 < args.len() {
            target = Some(args[i + 1].clone());
            i += 2;
        } else if !args[i].starts_with('-') {
            target = Some(args[i].clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    let p = target.unwrap_or_default();
    if recursive {
        format!("remove {} recursively", quote_hsb(&convert_var_interp(&p)))
    } else {
        format!("remove {}", quote_hsb(&convert_var_interp(&p)))
    }
}

fn translate_cp_mv(verb: &str, args: &[String], raw: &str) -> String {
    let positional: Vec<&String> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .collect();
    if positional.len() >= 2 {
        format!(
            "{} {} to {}",
            verb,
            quote_hsb(&convert_var_interp(positional[0])),
            quote_hsb(&convert_var_interp(positional[1]))
        )
    } else {
        format!("run {}", quote_hsb(raw))
    }
}

fn translate_chmod(args: &[String], raw: &str) -> String {
    let positional: Vec<&String> = args.iter().filter(|a| !a.starts_with("-R")).collect();
    if positional.len() >= 2 {
        let mode_raw = positional[0].as_str();
        let mode_english = match mode_raw {
            "+x" | "755" | "0755" => "executable",
            "600" | "0600" => "private",
            "444" | "0444" => "read only",
            "644" | "0644" => "read and write",
            other => other,
        };
        format!(
            "change permissions of {} to {}",
            quote_hsb(positional[1]),
            quote_hsb(mode_english)
        )
    } else {
        format!("run {}", quote_hsb(raw))
    }
}

fn translate_curl(args: &[String], raw: &str) -> String {
    let mut url = None;
    let mut out_file = None;
    let mut i = 0;
    while i < args.len() {
        if (args[i] == "-o" || args[i] == "--output") && i + 1 < args.len() {
            out_file = Some(args[i + 1].clone());
            i += 2;
        } else if !args[i].starts_with('-') && url.is_none() {
            url = Some(args[i].clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    match (url, out_file) {
        (Some(u), Some(dest)) => format!("download {} to {}", quote_hsb(&u), quote_hsb(&dest)),
        (Some(u), None) => format!("fetch json from {}", quote_hsb(&u)),
        _ => format!("run {}", quote_hsb(raw)),
    }
}

fn translate_tar(args: &[String], raw: &str) -> String {
    let positional: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let flags: String = args
        .iter()
        .filter(|a| a.starts_with('-'))
        .cloned()
        .collect::<Vec<_>>()
        .join("");
    if flags.contains('c') && positional.len() >= 2 {
        format!(
            "compress {} to {}",
            quote_hsb(positional[1]),
            quote_hsb(positional[0])
        )
    } else if flags.contains('x') && !positional.is_empty() {
        let dest = if args.contains(&"-C".to_string()) && positional.len() >= 2 {
            positional[1].as_str()
        } else {
            "."
        };
        format!("extract {} to {}", quote_hsb(positional[0]), quote_hsb(dest))
    } else {
        format!("run {}", quote_hsb(raw))
    }
}

fn translate_zip(args: &[String], raw: &str) -> String {
    let positional: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    if positional.len() >= 2 {
        format!(
            "compress {} to {}",
            quote_hsb(positional[1]),
            quote_hsb(positional[0])
        )
    } else {
        format!("run {}", quote_hsb(raw))
    }
}

fn translate_unzip(args: &[String], raw: &str) -> String {
    let mut arc = None;
    let mut dest = ".".to_string();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-d" && i + 1 < args.len() {
            dest = args[i + 1].clone();
            i += 2;
        } else if !args[i].starts_with('-') && arc.is_none() {
            arc = Some(args[i].clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    match arc {
        Some(a) => format!("extract {} to {}", quote_hsb(&a), quote_hsb(&dest)),
        None => format!("run {}", quote_hsb(raw)),
    }
}

fn translate_where_object(raw: &str) -> String {
    let inner = raw
        .split_once('{')
        .map(|(_, r)| r.trim_end_matches('}').trim())
        .unwrap_or(raw);
    let cleaned = inner.replace("$_.", "");
    let parts: Vec<&str> = cleaned.split_whitespace().collect();
    if parts.len() >= 3 {
        let field = parts[0];
        let op_str = match parts[1].to_ascii_lowercase().as_str() {
            "-eq" | "==" => "equals",
            "-ne" | "!=" => "does not equal",
            "-gt" | ">" => "is greater than",
            "-ge" | ">=" => "is at least",
            "-lt" | "<" => "is less than",
            "-le" | "<=" => "is at most",
            "-match" | "-like" => "contains",
            _ => "equals",
        };
        let val = parts[2..].join(" ");
        return format!("where {} {} {}", field, op_str, val);
    }
    format!("run {}", quote_hsb(raw))
}

fn translate_select_object(args: &[String], raw: &str) -> String {
    let fields: Vec<String> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(|a| a.trim_matches(',').to_string())
        .filter(|a| !a.is_empty())
        .collect();
    if fields.is_empty() {
        format!("run {}", quote_hsb(raw))
    } else {
        format!("select {}", fields.join(", "))
    }
}

fn translate_condition(cond: &str) -> String {
    let clean = cond
        .trim()
        .trim_start_matches("[[")
        .trim_end_matches("]]")
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();

    let words = split_shell_words(clean);
    if words.len() == 2 && words[0] == "-f" {
        return format!("file {} exists", quote_hsb(&convert_var_interp(&words[1])));
    }
    if words.len() == 2 && words[0] == "-d" {
        return format!("directory {} exists", quote_hsb(&convert_var_interp(&words[1])));
    }
    if words.len() == 2 && words[0] == "-e" {
        return format!("{} exists", quote_hsb(&convert_var_interp(&words[1])));
    }
    if words.len() >= 3 {
        let left = words[0].trim_start_matches('$');
        let op = match words[1].as_str() {
            "==" | "=" | "-eq" => "equals",
            "!=" | "-ne" => "does not equal",
            "-gt" | ">" => "is greater than",
            "-ge" | ">=" => "is at least",
            "-lt" | "<" => "is less than",
            "-le" | "<=" => "is at most",
            _ => words[1].as_str(),
        };
        let right = translate_expr(&words[2..].join(" "), false);
        return format!("{} {} {}", left, op, right);
    }
    clean.to_string()
}

fn translate_expr(raw: &str, _is_pwsh: bool) -> String {
    let t = raw.trim();
    if t.parse::<i64>().is_ok() || t.parse::<f64>().is_ok() || t == "true" || t == "false" {
        return t.to_string();
    }
    if let Some(var) = t.strip_prefix('$') {
        let clean = var.trim_matches(|c| c == '{' || c == '}');
        if !clean.is_empty() && clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return clean.to_string();
        }
    }
    if (t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')) {
        let inner = &t[1..t.len() - 1];
        return quote_hsb(&convert_var_interp(inner));
    }
    quote_hsb(&convert_var_interp(t))
}

fn convert_var_interp(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let name: String = chars[i + 2..i + 2 + end].iter().collect();
                    out.push('{');
                    out.push_str(&name);
                    out.push('}');
                    i = i + 2 + end + 1;
                    continue;
                }
            } else if chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_' {
                let mut end = i + 1;
                while end < chars.len()
                    && (chars[end].is_ascii_alphanumeric() || chars[end] == '_')
                {
                    end += 1;
                }
                let name: String = chars[i + 1..end].iter().collect();
                out.push('{');
                out.push_str(&name);
                out.push('}');
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn quote_hsb(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn extract_redirections(raw: &str) -> (String, Vec<String>) {
    let mut redirs = Vec::new();
    let words = split_shell_words(raw);
    let mut kept = Vec::new();
    let mut i = 0;
    while i < words.len() {
        match words[i].as_str() {
            "2>&1" => {
                redirs.push("merging errors into output".to_string());
                i += 1;
            }
            ">" if i + 1 < words.len() => {
                redirs.push(format!("saving output to {}", quote_hsb(&words[i + 1])));
                i += 2;
            }
            ">>" if i + 1 < words.len() => {
                redirs.push(format!("appending output to {}", quote_hsb(&words[i + 1])));
                i += 2;
            }
            "2>" if i + 1 < words.len() => {
                redirs.push(format!("saving errors to {}", quote_hsb(&words[i + 1])));
                i += 2;
            }
            "2>>" if i + 1 < words.len() => {
                redirs.push(format!("appending errors to {}", quote_hsb(&words[i + 1])));
                i += 2;
            }
            "<" if i + 1 < words.len() => {
                redirs.push(format!("reading input from {}", quote_hsb(&words[i + 1])));
                i += 2;
            }
            _ => {
                kept.push(words[i].clone());
                i += 1;
            }
        }
    }
    (kept.join(" "), redirs)
}

fn split_chain_ops(s: &str) -> Vec<(Option<&'static str>, String)> {
    let mut result = Vec::new();
    let mut cur = String::new();
    let mut pending_op: Option<&'static str> = None;
    let chars: Vec<char> = s.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            cur.push(c);
            if c == q && (i == 0 || chars[i - 1] != '\\') {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
            cur.push(c);
            i += 1;
            continue;
        }
        if i + 1 < chars.len() && c == '&' && chars[i + 1] == '&' {
            result.push((pending_op, std::mem::take(&mut cur)));
            pending_op = Some(" and if that succeeds ");
            i += 2;
            continue;
        }
        if i + 1 < chars.len() && c == '|' && chars[i + 1] == '|' {
            result.push((pending_op, std::mem::take(&mut cur)));
            pending_op = Some(" or if that fails ");
            i += 2;
            continue;
        }
        cur.push(c);
        i += 1;
    }
    if !cur.trim().is_empty() || result.is_empty() {
        result.push((pending_op, cur));
    }
    result
}

fn split_outside_quotes(s: &str, delim: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            cur.push(c);
            if c == q && (i == 0 || chars[i - 1] != '\\') {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            cur.push(c);
        } else if c == delim {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
        i += 1;
    }
    parts.push(cur);
    parts
}

fn split_shell_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut brace_depth = 0usize;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == q && (i == 0 || chars[i - 1] != '\\') {
                quote = None;
            } else {
                cur.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c == '{' {
            brace_depth += 1;
            cur.push(c);
        } else if c == '}' && brace_depth > 0 {
            brace_depth -= 1;
            cur.push(c);
        } else if c.is_whitespace() && brace_depth == 0 {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
        i += 1;
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}
