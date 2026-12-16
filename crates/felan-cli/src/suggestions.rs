pub(crate) const DAEMON_COMMANDS: &[&str] =
    &["status", "start", "foreground", "stop", "restart", "logs"];
const TOP_LEVEL_COMMANDS: &[&str] = &["daemon", "update", "savings", "acp", "voice"];

fn transposed(a: &[u16], b: &[u16]) -> bool {
    a.len() >= 2 && b.len() == a.len() && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..]
}

fn suffixes<'a, 'b>(a: &'a [u16], b: &'b [u16]) -> (&'a [u16], &'b [u16]) {
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    (&a[i..], &b[i..])
}

fn one_edit(a: &[u16], b: &[u16]) -> bool {
    let (a, b) = suffixes(a, b);
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => a == &b[1..],
        std::cmp::Ordering::Greater => &a[1..] == b,
        std::cmp::Ordering::Equal => !a.is_empty() && (a[1..] == b[1..] || transposed(a, b)),
    }
}

fn suggestion<'a>(input: &str, candidates: impl Iterator<Item = &'a str>) -> Option<usize> {
    if input.len() < 3 || !input.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let input_units = units(input);
    let mut matched = None;
    for (i, candidate) in candidates.enumerate() {
        if input == candidate {
            return None;
        }
        let len = candidate.encode_utf16().count();
        if len >= 4
            && len.abs_diff(input_units.len()) <= 1
            && one_edit(&input_units, &units(candidate))
        {
            if matched.is_some() {
                return None;
            }
            matched = Some(i);
        }
    }
    matched
}

fn has_only_options(args: &[String], flags: &[&str], value_flags: &[&str]) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if flags.contains(&arg.as_str()) {
            continue;
        }
        if !value_flags.contains(&arg.as_str())
            || !args
                .next()
                .is_some_and(|s| !s.is_empty() && !s.starts_with('-'))
        {
            return false;
        }
    }
    true
}

pub(crate) fn suggest_command<'a>(input: &str, candidates: &'a [&str]) -> Option<&'a str> {
    suggestion(input, candidates.iter().copied()).map(|index| candidates[index])
}

pub(crate) fn suggest_top_level_command(args: &[String]) -> Option<&'static str> {
    let input = args.first()?;
    if args.iter().any(|a| a == "--") {
        return None;
    }
    let candidate = suggest_command(input, TOP_LEVEL_COMMANDS)?;
    let valid = if args.len() == 1 {
        let (a, b) = (units(input), units(candidate));
        let (a, b) = suffixes(&a, &b);
        transposed(a, b)
    } else {
        match candidate {
            "daemon" => {
                let skip = if DAEMON_COMMANDS.contains(&args[1].as_str()) {
                    2
                } else {
                    1
                };
                has_only_options(
                    &args[skip..],
                    &["--force", "--help", "-h"],
                    &["--daemon-runtime", "--host-config"],
                )
            }
            "savings" => has_only_options(
                &args[1..],
                &["--project", "--daily", "--monthly", "--help"],
                &["--session", "--format"],
            ),
            "voice" => has_only_options(
                &args[1..],
                &["--background", "--call", "--help", "-h"],
                &["--focus", "--daemon-runtime"],
            ),
            _ => false,
        }
    };
    valid.then_some(candidate)
}

fn units(input: &str) -> Vec<u16> {
    input.encode_utf16().collect()
}
