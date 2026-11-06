//! Codex's `apply_patch` format:
//!
//! ```text
//! *** Begin Patch
//! *** Add File: hello.ts
//! +export const a = 1;
//! *** Update File: cart.ts
//! *** Move to: src/cart.ts
//! @@ export function total(items) {
//! -  return 0;
//! +  return items.length;
//! *** Delete File: old.ts
//! *** End Patch
//! ```

/// What a patch does to one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchFile {
    /// The path after the patch (the `Move to` path when there is one),
    /// as written in the patch (usually relative to the session's cwd).
    pub path: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub deleted: bool,
}

pub fn parse(text: &str) -> Vec<PatchFile> {
    let mut out: Vec<PatchFile> = Vec::new();
    let mut current: Option<PatchFile> = None;
    for line in text.lines() {
        let header = |prefix: &str| line.strip_prefix(prefix).map(|p| p.trim().to_string());
        if let Some(path) = header("*** Add File: ").or_else(|| header("*** Update File: ")) {
            out.extend(current.take());
            current = Some(PatchFile {
                path,
                added: Vec::new(),
                removed: Vec::new(),
                deleted: false,
            });
            continue;
        }
        if let Some(path) = header("*** Delete File: ") {
            out.extend(current.take());
            out.push(PatchFile {
                path,
                added: Vec::new(),
                removed: Vec::new(),
                deleted: true,
            });
            continue;
        }
        if let Some(to) = header("*** Move to: ") {
            if let Some(c) = current.as_mut() {
                c.path = to;
            }
            continue;
        }
        if line.starts_with("*** ") {
            // Begin Patch, End Patch, End of File.
            continue;
        }
        let Some(c) = current.as_mut() else { continue };
        if let Some(added) = line.strip_prefix('+') {
            c.added.push(added.to_string());
        } else if let Some(removed) = line.strip_prefix('-') {
            c.removed.push(removed.to_string());
        }
    }
    out.extend(current);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_adds_updates_moves_and_deletes() {
        let text = "*** Begin Patch\n*** Add File: hello.ts\n+export const a = 1;\n+\n\
*** Update File: src/old.ts\n*** Move to: src/new.ts\n@@ ctx\n context\n-old\n+new\n*** End of File\n\
*** Delete File: gone.ts\n*** End Patch\n";
        let files = parse(text);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].path, "hello.ts");
        assert_eq!(files[0].added, vec!["export const a = 1;", ""]);
        assert_eq!(files[1].path, "src/new.ts");
        assert_eq!(files[1].added, vec!["new"]);
        assert_eq!(files[1].removed, vec!["old"]);
        assert!(files[2].deleted);
        assert!(parse("not a patch").is_empty());
    }
}
