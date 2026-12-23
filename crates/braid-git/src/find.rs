//! Finding a file of the checkout by name.

use crate::{Repo, Result, split_z};

impl Repo {
    /// The files, tracked or new but not ignored, whose path has every word
    /// of `query` in it: names before folders, short paths before long ones.
    pub fn find_files(&self, query: &str, limit: usize) -> Result<Vec<String>> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let out = self.run(&[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])?;
        let mut found: Vec<(u8, usize, String)> = split_z(&out)
            .into_iter()
            .filter_map(|path| Some((rank(&path, &words)?, path.len(), path)))
            .collect();
        found.sort_unstable();
        // A file in conflict is listed once per side.
        found.dedup();
        found.truncate(limit);
        Ok(found.into_iter().map(|f| f.2).collect())
    }
}

/// How well a path fits, best first; None when a word isn't in it.
fn rank(path: &str, words: &[String]) -> Option<u8> {
    let path = path.to_lowercase();
    if !words.iter().all(|w| path.contains(w.as_str())) {
        return None;
    }
    let name = path.rsplit('/').next().unwrap_or(&path);
    let first = words.first()?.as_str();
    Some(
        if name == first || name.rsplit_once('.').is_some_and(|(stem, _)| stem == first) {
            0
        } else if name.starts_with(first) {
            1
        } else if words.iter().all(|w| name.contains(w.as_str())) {
            2
        } else if name.contains(first) {
            3
        } else {
            4
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_rank_above_folders() {
        let words = |q: &str| -> Vec<String> { q.split(' ').map(str::to_string).collect() };
        let r = |p: &str, q: &str| rank(p, &words(q));
        assert_eq!(r("src/Cart.ts", "cart"), Some(0));
        assert_eq!(r("src/cart.test.ts", "cart"), Some(1));
        assert_eq!(r("src/MyCart.ts", "cart"), Some(2));
        assert_eq!(r("cart/index.ts", "cart"), Some(4));
        assert_eq!(r("shop/cart.ts", "cart shop"), Some(0));
        assert_eq!(r("shop/list.ts", "cart shop"), None);
    }
}
