#![forbid(unsafe_code)]

const DAEMON_COMMANDS: &[&str] = &["status", "start", "foreground", "stop", "restart", "logs"];
const TOP_LEVEL_COMMANDS: &[&str] = &["daemon", "update", "savings", "acp"];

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
    let units = crate::utf16::units(input);
    let mut matched = None;
    for (i, candidate) in candidates.enumerate() {
        if input == candidate {
            return None;
        }
        let len = candidate.encode_utf16().count();
        if len >= 4
            && len.abs_diff(units.len()) <= 1
            && one_edit(&units, &crate::utf16::units(candidate))
        {
            if matched.is_some() {
                return None;
            }
            matched = Some(i);
        }
    }
    matched
}

fn comparable(v: &serde_json::Value) -> Result<String, String> {
    crate::js::string_units(v)
        .map(|u| String::from_utf16_lossy(&u))
        .ok_or_else(|| "TypeError: expected a string".into())
}

pub fn suggest_command(
    input: serde_json::Value,
    candidates: serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    let input = comparable(&input)?;
    let candidates = candidates
        .as_array()
        .ok_or_else(|| "TypeError: candidates.includes is not a function".to_owned())?;
    let strings = candidates
        .iter()
        .map(comparable)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(suggestion(&input, strings.iter().map(String::as_str)).map(|i| candidates[i].clone()))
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

pub fn suggest_top_level_command(args: serde_json::Value) -> Result<Option<String>, String> {
    let args = args
        .as_array()
        .ok_or_else(|| "TypeError: args.includes is not a function".to_owned())?
        .iter()
        .map(comparable)
        .collect::<Result<Vec<_>, _>>()?;
    let Some(input) = args.first() else {
        return Ok(None);
    };
    if args.iter().any(|a| a == "--") {
        return Ok(None);
    }
    let Some(candidate) =
        suggestion(input, TOP_LEVEL_COMMANDS.iter().copied()).map(|i| TOP_LEVEL_COMMANDS[i])
    else {
        return Ok(None);
    };
    let valid = if args.len() == 1 {
        let (a, b) = (crate::utf16::units(input), crate::utf16::units(candidate));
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
            _ => false,
        }
    };
    Ok(valid.then(|| candidate.to_owned()))
}
