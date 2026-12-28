use super::*;

pub(crate) fn parse_session_gid(line: &[u8]) -> Option<&str> {
    let rest = line.strip_prefix(b" gid=")?;
    let end = rest
        .iter()
        .position(|&b| b == b' ' || b == b'\t' || b == b'\r')
        .unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).ok()
}

/// Pure rewrite of an aria2 session file: drop every download entry whose
/// `gid=` appears in `errors`. Preserves every byte of the input that
/// isn't part of a removed entry (option lines, the URI's trailing tab,
/// and blank-line separators between entries stay in place).
pub(crate) fn filter_error_session_blocks(
    raw: &[u8],
    errors: &HashSet<String>,
) -> (Vec<u8>, usize) {
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0usize;
    for (i, &b) in raw.iter().enumerate() {
        if b != b'\n' {
            continue;
        }
        let mut end = i;
        if end > start && raw[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(&raw[start..end]);
        start = i + 1;
    }
    if start < raw.len() {
        let mut end = raw.len();
        if end > start && raw[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(&raw[start..end]);
    }
    let total = lines.len();
    if total == 0 {
        return (raw.to_vec(), 0);
    }

    let mut entries: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut body_started = false;
    let mut pending: Vec<usize> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let only_ws = line.iter().all(|&b| b == b' ' || b == b'\t' || b == b'\r');
        let is_blank = line.is_empty() || only_ws;
        let is_indent = !is_blank && line[0] == b' ';

        if is_blank {
            if !current.is_empty() && body_started {
                entries.push(std::mem::take(&mut current));
                body_started = false;
            }
            pending.push(idx);
            continue;
        }

        if is_indent {
            if current.is_empty() {
                let mut v = std::mem::take(&mut pending);
                v.push(idx);
                current = v;
            } else {
                current.push(idx);
            }
            body_started = true;
            continue;
        }

        if !current.is_empty() && body_started {
            entries.push(std::mem::take(&mut current));
            body_started = false;
        }
        if current.is_empty() {
            let mut v = std::mem::take(&mut pending);
            v.push(idx);
            current = v;
        } else {
            current.push(idx);
        }
    }
    if !current.is_empty() {
        entries.push(current);
    } else if !pending.is_empty() {
        if let Some(last) = entries.last_mut() {
            last.extend(pending);
        } else {
            for li in pending {
                entries.push(vec![li]);
            }
        }
    }

    let mut keep_line = vec![false; total];
    let mut dropped = 0usize;
    for entry in &entries {
        let mut gid = entry.iter().filter_map(|&li| parse_session_gid(lines[li]));
        let drop = gid.next().is_some_and(|g| errors.contains(g));
        if drop {
            dropped += 1;
            continue;
        }
        for &li in entry {
            keep_line[li] = true;
        }
    }
    if dropped == 0 {
        return (raw.to_vec(), 0);
    }

    let trailing_nl = raw.last() == Some(&b'\n');
    let mut out: Vec<u8> = Vec::with_capacity(raw.len());
    for (i, line) in lines.iter().enumerate() {
        if !keep_line[i] {
            continue;
        }
        out.extend_from_slice(line);
        if i + 1 < total || trailing_nl {
            out.push(b'\n');
        }
    }
    (out, dropped)
}

pub(crate) fn strip_error_tasks_from_session(session_file: &Path, db_path: &Path) -> usize {
    let raw = match std::fs::read(session_file) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "session strip: read failed");
            return 0;
        }
    };
    if raw
        .iter()
        .all(|&b| b == b'\n' || b == b' ' || b == b'\t' || b == b'\r')
    {
        return 0;
    }
    let errors = crate::db::error_gids(db_path);
    if errors.is_empty() {
        return 0;
    }
    let (out, dropped) = filter_error_session_blocks(&raw, &errors);
    if dropped == 0 {
        return 0;
    }
    if let Err(e) = std::fs::write(session_file, &out) {
        tracing::warn!(error = %e, "session strip: write failed");
        return 0;
    }
    tracing::info!(
        count = dropped,
        "startup: stripped error-state entries from session.txt"
    );
    dropped
}
