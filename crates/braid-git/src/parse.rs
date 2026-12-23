//! Parsers for git's `-z` output.

use crate::{Commit, Error, LineChange, Rename, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumstatEntry {
    /// The path after the change (the new path for a rename).
    pub path: String,
    /// Where a renamed file was.
    pub orig: Option<String>,
    pub change: LineChange,
}

/// Parses `--numstat -z` output. A plain record is `A\tD\tpath\0`; a rename
/// is `A\tD\t\0old\0new\0`; binary files show `-` for both counts.
pub fn parse_numstat(bytes: &[u8]) -> Result<Vec<NumstatEntry>> {
    let mut fields = bytes.split(|b| *b == 0);
    let mut out = Vec::new();
    while let Some(record) = fields.next() {
        if record.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(record);
        let mut parts = text.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(Error::Unexpected(format!("numstat record `{text}`")));
        };
        let binary = a == "-" || d == "-";
        let added = if binary { 0 } else { count(a)? };
        let removed = if binary { 0 } else { count(d)? };
        let mut orig = None;
        let path = if path.is_empty() {
            // Rename: the old path, then the new one, follow as fields.
            orig = fields
                .next()
                .map(|o| String::from_utf8_lossy(o).into_owned());
            let new = fields
                .next()
                .ok_or_else(|| Error::Unexpected("numstat rename without a new path".into()))?;
            String::from_utf8_lossy(new).into_owned()
        } else {
            path.to_string()
        };
        out.push(NumstatEntry {
            path,
            orig,
            change: LineChange {
                added,
                removed,
                binary,
            },
        });
    }
    Ok(out)
}

fn count(s: &str) -> Result<u64> {
    s.parse()
        .map_err(|_| Error::Unexpected(format!("line count `{s}`")))
}

/// Parses `--name-status -z` output and keeps the renames.
pub fn parse_renames(bytes: &[u8]) -> Result<Vec<Rename>> {
    let mut fields = bytes
        .split(|b| *b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned());
    let mut out = Vec::new();
    while let Some(status) = fields.next() {
        if status.is_empty() {
            continue;
        }
        let first = status.chars().next().unwrap_or(' ');
        match first {
            'R' | 'C' => {
                let from = fields
                    .next()
                    .ok_or_else(|| Error::Unexpected(format!("`{status}` without paths")))?;
                let to = fields
                    .next()
                    .ok_or_else(|| Error::Unexpected(format!("`{status}` without a new path")))?;
                if first == 'R' {
                    let similarity = status[1..].parse().unwrap_or(0);
                    out.push(Rename {
                        from,
                        to,
                        similarity,
                    });
                }
            }
            _ => {
                // One path follows every other status.
                fields.next();
            }
        }
    }
    Ok(out)
}

/// Parses `log -z --format=%H%x1f%an%x1f%at%x1f%s`.
pub fn parse_log(bytes: &[u8]) -> Result<Vec<Commit>> {
    let mut out = Vec::new();
    for record in bytes.split(|b| *b == 0) {
        if record.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(record);
        let mut parts = text.trim_start_matches('\n').splitn(4, '\u{1f}');
        let (Some(sha), Some(author), Some(time), Some(subject)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::Unexpected(format!("log record `{text}`")));
        };
        out.push(Commit {
            sha: sha.to_string(),
            author: author.to_string(),
            time: time
                .parse()
                .map_err(|_| Error::Unexpected(format!("commit time `{time}`")))?,
            subject: subject.to_string(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numstat_handles_plain_renamed_and_binary_records() {
        let raw = b"1\t0\t\x00one.txt\x00moved.txt\x00-\t-\tbin.dat\x003\t2\tsrc/a b.ts\x00";
        let entries = parse_numstat(raw).unwrap();
        let got: Vec<(&str, u64, u64, bool)> = entries
            .iter()
            .map(|e| {
                (
                    e.path.as_str(),
                    e.change.added,
                    e.change.removed,
                    e.change.binary,
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("moved.txt", 1, 0, false),
                ("bin.dat", 0, 0, true),
                ("src/a b.ts", 3, 2, false),
            ]
        );
    }

    #[test]
    fn name_status_keeps_only_renames() {
        let raw = b"R085\0one.txt\0moved.txt\0M\0two.txt\0C100\0a\0b\0D\0gone\0";
        let renames = parse_renames(raw).unwrap();
        assert_eq!(
            renames,
            vec![Rename {
                from: "one.txt".into(),
                to: "moved.txt".into(),
                similarity: 85
            }]
        );
    }

    #[test]
    fn log_records_split_on_unit_separators() {
        let raw = b"abc\x1fAna\x1f1793901821\x1ffix: a\x1fb\0def\x1fBo\x1f1\x1ffirst\0";
        let commits = parse_log(raw).unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "fix: a\u{1f}b");
        assert_eq!(commits[1].time, 1);
    }
}
