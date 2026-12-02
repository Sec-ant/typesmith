//! Parse compiler diagnostics and distinguish source errors from configuration failures.
use super::failure;
use crate::model::Diagnostic;
use std::{path::Path, process::Output};

pub(super) fn repeats_error(
    list: &Output,
    root: &Path,
    errors: &[Diagnostic],
    global: bool,
) -> Result<bool, String> {
    if !list.stderr.is_empty() || !matches!(list.status.code(), Some(0..=2)) {
        return Err(failure(list));
    }
    let text =
        std::str::from_utf8(&list.stdout).map_err(|e| format!("invalid TSRS listing: {e}"))?;
    let mut repeated = false;
    let mut diagnosed = false;
    let mut continuation = false;
    for line in text.lines().filter(|line| !line.is_empty()) {
        if root.join(line).is_file() {
            continuation = false;
        } else if let Some(observed) = parse_header(line, root) {
            repeated |= observed.file.is_none() == global
                && errors.iter().any(|d| {
                    d.code == observed.code
                        && d.file == observed.file
                        && d.message.lines().next() == observed.message.lines().next()
                });
            diagnosed = true;
            continuation = true;
        } else if !(continuation && line.starts_with(char::is_whitespace)) {
            return Err(format!("unrecognized TSRS file listing: {line}"));
        }
    }
    if diagnosed == list.status.success() {
        return Err(failure(list));
    }
    Ok(repeated)
}

pub(super) fn parse_diagnostics(text: &str, root: &Path) -> Result<Vec<Diagnostic>, String> {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        if let Some(diagnostic) = parse_header(line, root) {
            diagnostics.push(diagnostic);
        } else if line.starts_with(char::is_whitespace)
            && let Some(previous) = diagnostics.last_mut()
        {
            previous.message.push('\n');
            previous.message.push_str(line);
        } else {
            return Err(format!("unrecognized tsrs diagnostic output: {line}"));
        }
    }
    Ok(diagnostics)
}

pub(super) fn parse_header(line: &str, root: &Path) -> Option<Diagnostic> {
    let parse = |file, line, column, body: &str| {
        let (code, message) = body.split_once(": ")?;
        Some(Diagnostic {
            file,
            line,
            column,
            code: code.parse().ok()?,
            message: message.to_owned(),
        })
    };
    if let Some(body) = line.strip_prefix("error TS")
        && let Some(global) = parse(None, None, None, body)
    {
        return Some(global);
    }
    let mut choices = line
        .match_indices("): error TS")
        .filter_map(|(offset, delimiter)| {
            let location = &line[..offset];
            let (file, position) = location.rsplit_once('(')?;
            let (row, column) = position.split_once(',')?;
            let row = row.parse::<usize>().ok().filter(|row| *row > 0)?;
            let column = column.parse::<usize>().ok().filter(|column| *column > 0)?;
            let path = Path::new(file);
            parse(
                Some(path.strip_prefix(root).unwrap_or(path).to_owned()),
                Some(row),
                Some(column),
                &line[offset + delimiter.len()..],
            )
        });
    let first = choices.next()?;
    let Some(second) = choices.next() else {
        return Some(first);
    };
    let mut known = [first, second].into_iter().chain(choices).filter(|choice| {
        choice
            .file
            .as_ref()
            .is_some_and(|file| root.join(file).is_file())
    });
    let choice = known.next()?;
    known.next().is_none().then_some(choice)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn preserves_header_like_text_inside_paths_and_messages() {
        let temp = tempfile::tempdir().unwrap();
        let name = "a(7,8): error TS9999: note.ts";
        std::fs::write(temp.path().join(name), "").unwrap();
        let message = "Cannot find module 'f(1,2): error TS2305: odd'.";
        let text = format!("{name}(1,2): error TS2307: {message}");
        let diag = parse_header(&text, temp.path()).unwrap();
        assert_eq!(diag.file.as_deref(), Some(Path::new(name)));
        assert_eq!(diag.code, 2307);
        assert_eq!(diag.message, message);
        std::fs::write(temp.path().join("a"), "").unwrap();
        assert!(parse_diagnostics(&text, temp.path()).is_err());
    }

    #[test]
    fn a_source_name_can_start_with_the_global_error_prefix() {
        let diag = parse_header(
            "error TS notes.ts(1,7): error TS2322: Type differs.",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(diag.file.as_deref(), Some(Path::new("error TS notes.ts")));
        assert_eq!(diag.code, 2322);
    }

    #[test]
    fn preserves_global_errors_and_chained_messages() {
        let mut diagnostics = parse_diagnostics(
            "error TS6053: No inputs.\r\nsrc/(a, b).ts(1,21): error TS2322: Type differs.\r\n  Property 'x' is missing.\r\n",
            Path::new("."),
        )
        .unwrap();
        let located = diagnostics.pop().unwrap();
        assert_eq!(located.file.as_deref(), Some(Path::new("src/(a, b).ts")));
        assert_eq!((located.line, located.column), (Some(1), Some(21)));
        assert_eq!(located.message, "Type differs.\n  Property 'x' is missing.");
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].file, None);
        assert_eq!(diagnostics[0].code, 6053);
    }

    #[test]
    fn rejects_truncated_or_unrecognized_output() {
        for line in [
            "Found zero errors",
            "src/a.ts(0,10): error TS2322: Cannot locate",
            "error TS2322: Type differs.\nchecker crashed",
        ] {
            assert!(parse_diagnostics(line, Path::new(".")).is_err());
        }
    }
}
