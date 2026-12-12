use crate::EditError;
use regex::Regex;

/// Change a single digest-pinned base image or explicit package version.
/// This checks syntax and scope only. The caller must verify artifact provenance.
/// No Dockerfile, shell command or expansion is executed.
pub fn update_dockerfile(source: &str, from: &str, to: &str) -> Result<String, EditError> {
    if source.len() > 1024 * 1024 || from.len().max(to.len()) > 512 || from == to {
        return Err(EditError::Invalid);
    }
    let instructions = parse(source, from.contains('='))?;
    let token = match from.split_once('=') {
        Some((name, _)) => package(&instructions, name, from, to)?,
        None => image(&instructions, from, to)?,
    };
    // All tokens are borrowed slices of source, so no search can accidentally
    // select an identical string in a comment or another instruction.
    let start = token.as_ptr() as usize - source.as_ptr() as usize;
    let mut result = source.to_owned();
    result.replace_range(start..start + token.len(), to);
    Ok(result)
}

fn pattern(expression: &str) -> Result<Regex, EditError> {
    Regex::new(expression).map_err(|_| EditError::Invalid)
}

struct Instruction<'a> {
    keyword: &'a str,
    value: &'a str,
}

impl Instruction<'_> {
    fn is(&self, keyword: &str) -> bool {
        self.keyword.eq_ignore_ascii_case(keyword)
    }
}

fn parse(source: &str, package: bool) -> Result<Vec<Instruction<'_>>, EditError> {
    let mut instructions = Vec::new();
    let mut continued = false;
    for raw in source.lines() {
        let line = raw.trim_ascii();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Never reinterpret heredoc bodies or continued lines as instructions.
        if raw.contains(['\0', '\r', '`']) || raw.contains("<<") {
            return Err(EditError::Invalid);
        }
        let skip = continued;
        continued = line.ends_with('\\');
        if !skip {
            let (keyword, value) = line.split_once([' ', '\t']).ok_or(EditError::Invalid)?;
            let instruction = Instruction {
                keyword,
                value: value.trim_ascii_start(),
            };
            if continued {
                reject_continued(&instruction, package)?;
            } else {
                instructions.push(instruction);
            }
        }
    }
    if continued || !instructions.iter().any(|i| i.is("FROM")) {
        return Err(EditError::Invalid);
    }
    Ok(instructions)
}

fn reject_continued(line: &Instruction<'_>, package: bool) -> Result<(), EditError> {
    if package || line.is("ARG") || line.is("FROM") || line.is("ENV") {
        return Err(EditError::Invalid);
    }
    Ok(())
}

fn unique<T>(mut matches: impl Iterator<Item = T>) -> Result<T, EditError> {
    let item = matches.next().ok_or(EditError::Stale)?;
    if matches.next().is_some() {
        return Err(EditError::Stale);
    }
    Ok(item)
}

fn image<'a>(lines: &[Instruction<'a>], from: &str, to: &str) -> Result<&'a str, EditError> {
    let pinned = pattern(concat!(
        r"^((?:[a-z0-9]+(?:[.-][a-z0-9]+)*:[1-9][0-9]{0,4}/)?",
        r"[a-z0-9]+(?:[./_-][a-z0-9]+)*):[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}",
        r"@sha256:[0-9a-f]{64}$"
    ))?;
    let repository = |value| {
        pinned
            .captures(value)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .ok_or(EditError::Invalid)
    };
    if repository(from)? != repository(to)? {
        return Err(EditError::Invalid);
    }
    let base = pattern(
        r"^(?:--platform=[A-Za-z0-9_./$\{\}-]+[ \t]+)?([^ \t]+)(?:[ \t]+(?i:AS)[ \t]+[A-Za-z0-9_.-]+)?$",
    )?;
    let bases: Vec<_> = lines
        .iter()
        .filter(|i| i.is("FROM"))
        .map(|i| {
            base.captures(i.value)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str())
                .ok_or(EditError::Invalid)
        })
        .collect::<Result<_, _>>()?;
    let literals = bases
        .iter()
        .copied()
        .filter(|&v| v == from)
        .map(|v| (None, v));
    let defaults = lines
        .iter()
        .filter(|i| i.is("ARG"))
        .filter_map(|i| i.value.split_once('='))
        .filter(|&(_, v)| v == from)
        .map(|(name, v)| (Some(name), v));
    let (arg, token) = unique(literals.chain(defaults))?;
    if let Some(name) = arg {
        check_image_arg(lines, &bases, name)?;
    }
    Ok(token)
}

fn check_image_arg(lines: &[Instruction<'_>], bases: &[&str], name: &str) -> Result<(), EditError> {
    if !pattern(r"^[A-Za-z_][A-Za-z0-9_]{0,127}$")?.is_match(name)
        || !lines
            .iter()
            .take_while(|i| !i.is("FROM"))
            .any(|i| declares(i, name))
    {
        return Err(EditError::Invalid);
    }
    unique(lines.iter().filter(|i| declares(i, name)))?;
    let simple = format!("${name}");
    let braced = format!("${{{name}}}");
    // A fallback, concatenation or alias could consume the same pin in another stage.
    let reference = unique(bases.iter().copied().filter(|v| v.contains('$')))?;
    if reference != simple && reference != braced {
        return Err(EditError::Invalid);
    }
    Ok(())
}

fn declares(line: &Instruction<'_>, name: &str) -> bool {
    (line.is("ARG") || line.is("ENV"))
        && line
            .value
            .split_ascii_whitespace()
            .any(|v| v.split('=').next() == Some(name))
}

fn package<'a>(
    lines: &[Instruction<'a>],
    name: &str,
    from: &str,
    to: &str,
) -> Result<&'a str, EditError> {
    let pin =
        pattern(r"^(?:[A-Z][A-Z0-9_]*_VERSION|[a-z0-9][a-z0-9.+-]*)=[0-9][a-zA-Z0-9.+~:-]*$")?;
    if !pin.is_match(from) || !pin.is_match(to) || !to.starts_with(&format!("{name}=")) {
        return Err(EditError::Invalid);
    }
    if name.ends_with("_VERSION") {
        let (index, arg) = unique(lines.iter().enumerate().filter(|(_, i)| declares(i, name)))?;
        if !arg.is("ARG") || arg.value != from || !lines[..index].iter().any(|i| i.is("FROM")) {
            return Err(EditError::Stale);
        }
        verify_install(&lines[index + 1..], name)?;
        return Ok(arg.value);
    }
    literal_pin(lines, name, from)
}

fn literal_pin<'a>(
    lines: &[Instruction<'a>],
    name: &str,
    from: &str,
) -> Result<&'a str, EditError> {
    let mut matched = None;
    for run in lines
        .iter()
        .skip_while(|i| !i.is("FROM"))
        .filter(|i| i.is("RUN") && i.value.contains(name))
    {
        // A shell expression may hide a second pin. Do not silently skip it.
        let args = install(run.value).ok_or(EditError::Invalid)?;
        for token in args.filter(|v| v.split('=').next() == Some(name)) {
            if token != from || matched.replace(token).is_some() {
                return Err(EditError::Stale);
            }
        }
    }
    matched.ok_or(EditError::Stale)
}

fn install(command: &str) -> Option<impl Iterator<Item = &str>> {
    // Only simple shell-form installs. Do not mistake text after a comment,
    // a command separator or inside a quoted string for an install argument.
    if !command
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" \t_+~.-:=${}".contains(&b))
    {
        return None;
    }
    let mut words = command.split_ascii_whitespace();
    match (words.next()?, words.next()?) {
        ("apt-get" | "apt", "install") | ("apk", "add") => Some(words),
        _ => None,
    }
}

fn verify_install(lines: &[Instruction<'_>], name: &str) -> Result<(), EditError> {
    let deb = pattern(&format!(
        r#"^"/packages/[a-z0-9.+-]+_\$\{{{name}\}}_[a-z0-9-]+\.deb"$"#
    ))?;
    let variable = pattern(&format!(r"^[a-z0-9.+-]+=\$(?:{name}|\{{{name}\}})$"))?;
    let mut runs = lines
        .iter()
        .take_while(|i| !i.is("FROM"))
        .filter(|i| i.is("RUN"));
    let used = runs.any(|i| {
        if let Some(paths) = i.value.strip_prefix("dpkg -i ") {
            return !paths.is_empty() && paths.split_ascii_whitespace().all(|p| deb.is_match(p));
        }
        install(i.value).is_some_and(|mut args| args.any(|v| variable.is_match(v)))
    });
    used.then_some(()).ok_or(EditError::Stale)
}
