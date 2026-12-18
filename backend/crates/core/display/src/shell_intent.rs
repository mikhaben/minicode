use minicode_kernel::{js_space, js_trim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellVerb {
    Read,
    Find,
    List,
    Edit,
    Write,
}

impl ShellVerb {
    pub const ALL: [ShellVerb; 5] = [
        ShellVerb::Read,
        ShellVerb::Find,
        ShellVerb::List,
        ShellVerb::Edit,
        ShellVerb::Write,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ShellVerb::Read => "Read",
            ShellVerb::Find => "Find",
            ShellVerb::List => "List",
            ShellVerb::Edit => "Edit",
            ShellVerb::Write => "Write",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellIntent {
    pub verb: ShellVerb,
    pub path: Option<String>,
    pub query: Option<String>,
    pub start_line: Option<u32>,
}

impl ShellIntent {
    fn of(verb: ShellVerb, path: String) -> ShellIntent {
        ShellIntent {
            verb,
            path: Some(path),
            query: None,
            start_line: None,
        }
    }
}

pub const MAX_COMMAND_UTF16_UNITS: usize = 2000;

const READABLE_BINS: [&str; 21] = [
    "cat", "bat", "batcat", "nl", "less", "more", "tac", "head", "tail", "sed", "grep", "egrep",
    "fgrep", "rgrep", "rg", "ag", "ack", "find", "ls", "tree", "tee",
];

const NOISE_BINS: [&str; 14] = [
    "cd", "echo", "printf", "pwd", "true", "false", "clear", ":", "wc", "sleep", "export", "unset",
    "alias", "wait",
];
const READ_BINS: [&str; 7] = ["cat", "bat", "batcat", "nl", "less", "more", "tac"];
const SEARCH_BINS: [&str; 7] = ["grep", "egrep", "fgrep", "rgrep", "rg", "ag", "ack"];
const GREP_VALUE_FLAGS: [&str; 28] = [
    "-e",
    "--regexp",
    "-f",
    "--file",
    "-A",
    "--after-context",
    "-B",
    "--before-context",
    "-C",
    "--context",
    "-m",
    "--max-count",
    "-d",
    "--directories",
    "-D",
    "--devices",
    "--include",
    "--exclude",
    "--exclude-dir",
    "-g",
    "--glob",
    "-t",
    "--type",
    "-j",
    "--threads",
    "--max-filesize",
    "--max-depth",
    "--max-columns",
];
const FIND_VALUE_FLAGS: [&str; 25] = [
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-wholename",
    "-iwholename",
    "-regex",
    "-iregex",
    "-type",
    "-mtime",
    "-mmin",
    "-ctime",
    "-cmin",
    "-atime",
    "-amin",
    "-size",
    "-maxdepth",
    "-mindepth",
    "-user",
    "-group",
    "-perm",
    "-exec",
    "-execdir",
    "-ok",
    "-printf",
];

pub(crate) fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub(crate) fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

pub(crate) fn strip_prefix_ascii_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

pub(crate) fn at_word_boundary(rest: &str) -> bool {
    !rest.chars().next().is_some_and(is_ascii_word)
}

pub(crate) fn strip_word_ci<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    strip_prefix_ascii_ci(text, word).filter(|rest| at_word_boundary(rest))
}

pub(crate) fn skip_js_space(text: &str) -> &str {
    text.trim_start_matches(js_space)
}

fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        !before.is_some_and(is_ascii_word) && at_word_boundary(&text[at + word.len()..])
    })
}

fn readable(text: &str) -> bool {
    READABLE_BINS.iter().any(|word| contains_word(text, word))
}

fn starts_with_verb_and_word(text: &str) -> bool {
    ShellVerb::ALL.iter().any(|verb| {
        text.strip_prefix(verb.as_str()).is_some_and(|rest| {
            let after = skip_js_space(rest);
            after.len() < rest.len() && !after.is_empty()
        })
    })
}

pub fn infer_shell_intent(command: &str) -> Option<ShellIntent> {
    let text = unwrap_shell_command(command);
    if text.is_empty() || text.encode_utf16().count() > MAX_COMMAND_UTF16_UNITS {
        return None;
    }
    if starts_with_verb_and_word(&text) || looks_unsafe(&text) {
        return None;
    }
    let write = extract_write_redirect(&text);
    if !readable(&text) && write.is_none() {
        return None;
    }

    let mut intents = Vec::new();
    for chain in split_top_level(&text, chain_sep) {
        let mut pipe_intent = None;
        for stage in split_top_level(&chain, pipe_sep) {
            let tokens = tokenize(&stage)?;
            if tokens.is_empty() {
                return None;
            }
            let argv: Vec<String> = tokens.into_iter().map(|token| token.value).collect();
            match classify_argv(&argv) {
                Classified::Opaque => return None,
                Classified::Noise => {}
                Classified::Intent(intent) => pipe_intent = Some(intent),
            }
        }
        intents.extend(pipe_intent);
    }

    if let Some(write) = write {
        let verb = if write.append {
            ShellVerb::Edit
        } else {
            ShellVerb::Write
        };
        return Some(ShellIntent::of(verb, write.path));
    }
    let ranked = || intents.iter().rev();
    ranked()
        .find(|item| matches!(item.verb, ShellVerb::Edit | ShellVerb::Write))
        .or_else(|| ranked().find(|item| matches!(item.verb, ShellVerb::Read | ShellVerb::Find)))
        .or_else(|| ranked().next())
        .cloned()
}

struct Wrapper {
    executables: &'static [&'static str],
    command_flag: fn(&str) -> bool,
    option_boundary: Option<fn(&str) -> bool>,
    consume_remainder: bool,
}

fn posix_command_flag(value: &str) -> bool {
    if value.eq_ignore_ascii_case("--command") {
        return true;
    }
    value.strip_prefix('-').is_some_and(|letters| {
        letters.chars().all(|c| c.is_ascii_alphabetic())
            && letters.chars().any(|c| c.eq_ignore_ascii_case(&'c'))
    })
}

fn powershell_command_flag(value: &str) -> bool {
    value.eq_ignore_ascii_case("-command") || value.eq_ignore_ascii_case("-c")
}

fn powershell_file_flag(value: &str) -> bool {
    value.eq_ignore_ascii_case("-file") || value.eq_ignore_ascii_case("-f")
}

fn cmd_command_flag(value: &str) -> bool {
    value.eq_ignore_ascii_case("/c")
}

const SHELL_WRAPPERS: [Wrapper; 3] = [
    Wrapper {
        executables: &["sh", "bash", "zsh", "dash", "ksh"],
        command_flag: posix_command_flag,
        option_boundary: None,
        consume_remainder: false,
    },
    Wrapper {
        executables: &["powershell", "powershell.exe", "pwsh", "pwsh.exe"],
        command_flag: powershell_command_flag,
        option_boundary: Some(powershell_file_flag),
        consume_remainder: true,
    },
    Wrapper {
        executables: &["cmd", "cmd.exe"],
        command_flag: cmd_command_flag,
        option_boundary: None,
        consume_remainder: true,
    },
];

fn is_quote(c: Option<char>) -> bool {
    matches!(c, Some('"' | '\''))
}

pub fn unwrap_shell_command(command: &str) -> String {
    let mut current = js_trim(command).to_owned();
    for _ in 0..2 {
        let Some(tokens) = tokenize(&current).filter(|tokens| tokens.len() >= 3) else {
            break;
        };
        let raw = &current[tokens[0].start..tokens[0].end];
        let quoted = is_quote(raw.chars().next()) && raw.chars().next() == raw.chars().next_back();
        let executable = if quoted { &raw[1..raw.len() - 1] } else { raw };
        let name = bin_name(executable);
        let Some(wrapper) = SHELL_WRAPPERS
            .iter()
            .find(|wrapper| wrapper.executables.contains(&name.as_str()))
        else {
            break;
        };
        let flag = tokens.iter().skip(1).position(|token| {
            wrapper
                .option_boundary
                .is_some_and(|boundary| boundary(&token.value))
                || (wrapper.command_flag)(&token.value)
        });
        let Some(flag) = flag.map(|at| at + 1) else {
            break;
        };
        if !(wrapper.command_flag)(&tokens[flag].value) {
            break;
        }
        let Some(command) = tokens.get(flag + 1) else {
            break;
        };
        let remainder = js_trim(&current[command.start..]);
        let quote = current[command.start..].chars().next();
        let sole_quoted = is_quote(quote)
            && current[..command.end].chars().next_back() == quote
            && tokens.len() == flag + 2;
        let script = if wrapper.consume_remainder && !sole_quoted {
            remainder
        } else {
            js_trim(&command.value)
        }
        .to_owned();
        if script.is_empty() || script == current {
            break;
        }
        current = script;
    }
    current
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

pub fn format_shell_intent(
    intent: &ShellIntent,
    path: Option<&str>,
    query: Option<&str>,
) -> Option<String> {
    if intent.verb == ShellVerb::Find {
        let query = nonempty(query).or(nonempty(intent.query.as_deref()))?;
        return Some(format!("Find {query}"));
    }
    let target = nonempty(path).or(nonempty(intent.path.as_deref()))?;
    Some(format!("{} {target}", intent.verb.as_str()))
}

fn readable_title_rest(after_verb: &str) -> Option<&str> {
    let rest = skip_js_space(after_verb);
    let spaces = &after_verb[..after_verb.len() - rest.len()];
    if spaces.is_empty() {
        return None;
    }
    if !rest.is_empty() {
        return (!rest.chars().any(is_line_terminator)).then_some(rest);
    }
    let last = spaces.chars().next_back()?;
    let held_back = spaces.len() - last.len_utf8();
    (held_back > 0 && !is_line_terminator(last)).then(|| &spaces[held_back..])
}

pub fn rewrite_readable_title(
    title: &str,
    path: Option<&str>,
    query: Option<&str>,
) -> Option<String> {
    ShellVerb::ALL.iter().find_map(|verb| {
        let rest = readable_title_rest(strip_prefix_ascii_ci(title, verb.as_str())?)?;
        Some(if *verb == ShellVerb::Find {
            format!("Find {}", nonempty(query).unwrap_or(rest))
        } else {
            format!("{} {}", verb.as_str(), nonempty(path).unwrap_or(rest))
        })
    })
}

enum Classified {
    Intent(ShellIntent),
    Noise,
    Opaque,
}

fn read_or_noise(path: Option<String>) -> Classified {
    path.map_or(Classified::Noise, |path| {
        Classified::Intent(ShellIntent::of(ShellVerb::Read, path))
    })
}

fn classify_argv(argv: &[String]) -> Classified {
    let bin = bin_name(&argv[0]);
    let bin = bin.as_str();
    if NOISE_BINS.contains(&bin) {
        Classified::Noise
    } else if READ_BINS.contains(&bin) {
        read_or_noise(last_file(&positional_args(argv, &[])))
    } else if bin == "head" || bin == "tail" {
        head_tail_intent(argv)
    } else if bin == "sed" {
        sed_intent(argv)
    } else if bin == "tee" {
        tee_intent(argv)
    } else if bin == "rg" && argv.iter().any(|arg| arg == "--files") {
        Classified::Intent(ShellIntent {
            verb: ShellVerb::Find,
            path: None,
            query: Some("files".into()),
            start_line: None,
        })
    } else if SEARCH_BINS.contains(&bin) {
        grep_intent(argv)
    } else if bin == "find" {
        find_intent(argv)
    } else if bin == "ls" || bin == "tree" {
        last_file(&positional_args(argv, &["--ignore", "-I", "--hide"]))
            .map_or(Classified::Noise, |path| {
                Classified::Intent(ShellIntent::of(ShellVerb::List, path))
            })
    } else {
        Classified::Opaque
    }
}

fn is_flag(arg: &str) -> bool {
    arg.starts_with('-') && arg != "-"
}

fn is_dash_number(arg: &str) -> bool {
    arg.strip_prefix('-')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn head_tail_intent(argv: &[String]) -> Classified {
    let mut files: Vec<&str> = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            files.extend(argv[i + 1..].iter().map(String::as_str));
            break;
        }
        if is_dash_number(arg) || matches!(arg, "-n" | "-c" | "-q" | "-v") {
            if matches!(arg, "-n" | "-c") {
                i += 1;
            }
        } else if arg.starts_with("-n") || arg == "--lines" || arg == "--bytes" {
            if arg == "--lines" || arg == "--bytes" {
                i += 1;
            }
        } else if !is_flag(arg) {
            files.push(arg);
        }
        i += 1;
    }
    read_or_noise(last_file(&files))
}

fn sed_intent(argv: &[String]) -> Classified {
    if argv.iter().any(|arg| is_sed_in_place(arg)) {
        return last_source_file(&argv[1..]).map_or(Classified::Opaque, |path| {
            Classified::Intent(ShellIntent::of(ShellVerb::Edit, path))
        });
    }
    let mut script: Option<&str> = None;
    let mut files: Vec<&str> = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            files.extend(argv[i + 1..].iter().map(String::as_str));
            break;
        }
        if arg == "-e" || arg == "--expression" {
            script = argv.get(i + 1).map(String::as_str);
            i += 2;
            continue;
        }
        if arg == "-f" || arg == "--file" {
            return Classified::Opaque;
        }
        let skipped = matches!(
            arg,
            "-n" | "--quiet"
                | "--silent"
                | "-E"
                | "-r"
                | "--regexp-extended"
                | "-l"
                | "--line-length"
        );
        if !skipped && !is_flag(arg) {
            if script.is_none_or(str::is_empty) {
                script = Some(arg);
            } else {
                files.push(arg);
            }
        }
        i += 1;
    }
    let Some(path) = last_file(&files) else {
        return Classified::Noise;
    };
    Classified::Intent(ShellIntent {
        start_line: sed_start_line(script),
        ..ShellIntent::of(ShellVerb::Read, path)
    })
}

fn tee_intent(argv: &[String]) -> Classified {
    let append = argv.iter().any(|arg| arg == "-a" || arg == "--append");
    let Some(path) = last_file(&positional_args(argv, &[])) else {
        return Classified::Opaque;
    };
    let verb = if append {
        ShellVerb::Edit
    } else {
        ShellVerb::Write
    };
    Classified::Intent(ShellIntent::of(verb, path))
}

fn grep_intent(argv: &[String]) -> Classified {
    let mut query: Option<&str> = None;
    let mut files: Vec<&str> = Vec::new();
    let unset = |query: Option<&str>| query.is_none_or(str::is_empty);
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            let rest = &argv[i + 1..];
            match rest.first() {
                Some(first) if unset(query) && !first.is_empty() => {
                    query = Some(first);
                    files.extend(rest[1..].iter().map(String::as_str));
                }
                _ => files.extend(rest.iter().map(String::as_str)),
            }
            break;
        }
        if arg == "-e" || arg == "--regexp" {
            query = argv.get(i + 1).map(String::as_str);
            i += 2;
            continue;
        }
        if GREP_VALUE_FLAGS.contains(&arg) {
            i += 2;
            continue;
        }
        if is_flag(arg) {
            if let Some(pattern) = arg.strip_prefix("-e").filter(|rest| !rest.is_empty()) {
                query = Some(pattern);
            }
        } else if unset(query) {
            query = Some(arg);
        } else {
            files.push(arg);
        }
        i += 1;
    }
    let Some(query) = query.filter(|query| !query.is_empty()) else {
        return Classified::Opaque;
    };
    Classified::Intent(ShellIntent {
        verb: ShellVerb::Find,
        path: last_file(&files),
        query: Some(query.to_owned()),
        start_line: None,
    })
}

fn find_intent(argv: &[String]) -> Classified {
    let mut query: Option<&str> = None;
    let mut path = None;
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if matches!(arg, "-name" | "-iname" | "-path" | "-ipath") {
            query = argv.get(i + 1).map(String::as_str);
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            if FIND_VALUE_FLAGS.contains(&arg) {
                i += 1;
            }
        } else if path.is_none() {
            path = tidy_path(arg);
        }
        i += 1;
    }
    let Some(query) = query.filter(|query| !query.is_empty()) else {
        return Classified::Opaque;
    };
    Classified::Intent(ShellIntent {
        verb: ShellVerb::Find,
        path,
        query: Some(query.to_owned()),
        start_line: None,
    })
}

fn positional_args<'a>(argv: &'a [String], value_flags: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--" {
            out.extend(argv[i + 1..].iter().map(String::as_str));
            break;
        }
        if is_flag(arg) {
            if value_flags.contains(&arg) {
                i += 1;
            }
        } else {
            out.push(arg);
        }
        i += 1;
    }
    out
}

fn last_file(files: &[&str]) -> Option<String> {
    files.iter().rev().find_map(|file| tidy_path(file))
}

fn last_source_file(args: &[String]) -> Option<String> {
    args.iter().rev().find_map(|arg| {
        if arg.is_empty() || arg.starts_with('-') || is_sed_script(arg) {
            return None;
        }
        tidy_path(arg)
    })
}

fn all_digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
}

fn is_sed_address_command(value: &str) -> bool {
    let Some(body) = value.strip_suffix(['s', 'p', 'd']) else {
        return false;
    };
    match body.split_once(',') {
        Some((first, last)) => all_digits(first) && all_digits(last),
        None => all_digits(body),
    }
}

fn is_sed_substitution(value: &str) -> bool {
    let units: Vec<u16> = value.encode_utf16().collect();
    if units.len() < 4 || units[0] != u16::from(b's') {
        return false;
    }
    let delimiter = units[1];
    if u8::try_from(delimiter).is_ok_and(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let breaks_dot = |unit: u16| matches!(unit, 0x0A | 0x0D | 0x2028 | 0x2029);
    for at in 3..units.len() {
        if breaks_dot(units[at - 1]) {
            return false;
        }
        if units[at] == delimiter {
            return true;
        }
    }
    false
}

fn is_sed_script(value: &str) -> bool {
    is_sed_address_command(value) || is_sed_substitution(value)
}

fn tidy_path(value: &str) -> Option<String> {
    if value.is_empty() || value == "-" || value == "/dev/stdin" || value == "/dev/stdout" {
        return None;
    }
    if value.contains('>') || value.contains('<') {
        return None;
    }
    let slashed = value.replace('\\', "/");
    let trimmed = slashed.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." || trimmed == "./" || trimmed == "/dev/null" {
        return None;
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn bin_name(token: &str) -> String {
    let slashed = token.replace('\\', "/");
    slashed
        .rsplit('/')
        .next()
        .unwrap_or(&slashed)
        .to_lowercase()
}

fn is_sed_in_place(arg: &str) -> bool {
    arg == "--in-place" || arg.starts_with("-i") || arg.starts_with("--in-place=")
}

fn sed_start_line(script: Option<&str>) -> Option<u32> {
    let body = script?.strip_suffix('p')?;
    let first = match body.split_once(',') {
        Some((first, last)) if all_digits(last) => first,
        Some(_) => return None,
        None => body,
    };
    if !all_digits(first) {
        return None;
    }
    first.parse().ok().filter(|line| *line > 0)
}

struct Scan {
    chars: Vec<char>,
}

impl Scan {
    fn new(text: &str) -> Scan {
        Scan {
            chars: text.chars().collect(),
        }
    }

    fn at(&self, i: usize) -> Option<char> {
        self.chars.get(i).copied()
    }

    fn slice(&self, from: usize, to: usize) -> String {
        self.chars[from..to].iter().collect()
    }

    fn unquoted(&self, mut visit: impl FnMut(usize, char) -> Option<usize>) -> bool {
        let mut quote: Option<char> = None;
        let mut i = 0;
        while i < self.chars.len() {
            let c = self.chars[i];
            let escapes = i + 1 < self.chars.len() && c == '\\';
            match quote {
                Some('"') if escapes => i += 2,
                Some(open) => {
                    if c == open {
                        quote = None;
                    }
                    i += 1;
                }
                None if c == '\'' || c == '"' => {
                    quote = Some(c);
                    i += 1;
                }
                None if escapes => i += 2,
                None => i = visit(i, c).unwrap_or(i + 1),
            }
        }
        quote.is_none()
    }
}

fn looks_unsafe(command: &str) -> bool {
    let scan = Scan::new(command);
    let mut substitutes = false;
    let closed = scan.unquoted(|i, c| {
        substitutes |= c == '`' || (c == '$' && matches!(scan.at(i + 1), Some('(' | '{')));
        None
    });
    substitutes || !closed
}

struct WriteRedirect {
    path: String,
    append: bool,
}

fn is_redirect_target_end(c: char) -> bool {
    js_space(c) || matches!(c, '|' | '&' | ';' | '<' | '>')
}

fn extract_write_redirect(command: &str) -> Option<WriteRedirect> {
    let scan = Scan::new(command);
    let mut found = None;
    scan.unquoted(|i, c| {
        if c != '>' {
            return None;
        }
        let mut j = i + 1;
        let append = scan.at(j) == Some('>');
        if append {
            j += 1;
        }
        while matches!(scan.at(j), Some(' ' | '\t')) {
            j += 1;
        }
        if scan.at(j) == Some('&') {
            return None;
        }
        let end = (j..scan.chars.len())
            .find(|at| is_redirect_target_end(scan.chars[*at]))
            .unwrap_or(scan.chars.len());
        let target = scan.slice(j, end);
        if target == "/dev/null" || target == "-" {
            return None;
        }
        if let Some(path) = tidy_path(&target) {
            found = Some(WriteRedirect { path, append });
        }
        Some(i.max(j + (end - j).max(1) - 1) + 1)
    });
    found
}

fn chain_sep(scan: &Scan, i: usize) -> usize {
    let (c, next) = (scan.at(i), scan.at(i + 1));
    match (c, next) {
        (Some('&'), Some('&')) | (Some('|'), Some('|')) | (Some('\r'), Some('\n')) => 2,
        (Some('\n' | '\r' | ';'), _) => 1,
        _ => 0,
    }
}

fn pipe_sep(scan: &Scan, i: usize) -> usize {
    usize::from(scan.at(i) == Some('|') && scan.at(i + 1) != Some('|'))
}

fn split_top_level(command: &str, sep_at: fn(&Scan, usize) -> usize) -> Vec<String> {
    let scan = Scan::new(command);
    let mut parts = Vec::new();
    let mut start = 0;
    scan.unquoted(|i, _| {
        let length = sep_at(&scan, i);
        if length == 0 {
            return None;
        }
        let part = scan.slice(start, i);
        let part = js_trim(&part);
        if !part.is_empty() {
            parts.push(part.to_owned());
        }
        start = i + length;
        Some(start)
    });
    let tail = scan.slice(start, scan.chars.len());
    let tail = js_trim(&tail);
    if !tail.is_empty() {
        parts.push(tail.to_owned());
    }
    parts
}

struct ShellToken {
    value: String,
    start: usize,
    end: usize,
}

fn is_token_break(c: char) -> bool {
    matches!(c, ' ' | '\t' | '|' | '&' | ';' | '<' | '>' | '(' | ')')
}

fn tokenize(stage: &str) -> Option<Vec<ShellToken>> {
    let chars: Vec<(usize, char)> = stage.char_indices().collect();
    let offset = |i: usize| chars.get(i).map_or(stage.len(), |(at, _)| *at);
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && is_token_break(chars[i].1) {
            i += 1;
        }
        if i >= chars.len() || chars[i].1 == '#' {
            break;
        }
        let start = i;
        let mut token = String::new();
        while i < chars.len() && !is_token_break(chars[i].1) {
            let c = chars[i].1;
            if c == '\'' {
                let end = (i + 1..chars.len()).find(|at| chars[*at].1 == '\'')?;
                token.extend(chars[i + 1..end].iter().map(|(_, c)| c));
                i = end + 1;
            } else if c == '"' {
                i += 1;
                while i < chars.len() && chars[i].1 != '"' {
                    if chars[i].1 == '\\' && i + 1 < chars.len() {
                        token.push(chars[i + 1].1);
                        i += 2;
                    } else {
                        token.push(chars[i].1);
                        i += 1;
                    }
                }
                if i >= chars.len() {
                    return None;
                }
                i += 1;
            } else if c == '\\' && i + 1 < chars.len() {
                token.push(chars[i + 1].1);
                i += 2;
            } else {
                token.push(c);
                i += 1;
            }
        }
        if !token.is_empty() {
            tokens.push(ShellToken {
                value: token,
                start: offset(start),
                end: offset(i),
            });
        }
    }
    Some(tokens)
}

#[cfg(test)]
mod tests;
