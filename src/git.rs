use anyhow::{Context, Result, ensure};
use std::{path::Path, process::Command};

pub struct Git<'a>(pub &'a Path);

impl Git<'_> {
    fn run(&self, args: &[&str]) -> Result<String> {
        let output = Command::new("git")
            .current_dir(self.0)
            .args(args)
            .output()
            .context("Starting Git")?;
        ensure!(
            output.status.success(),
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }
    fn branch(&self) -> Result<String> {
        self.run(&["symbolic-ref", "--short", "HEAD"])
            .context("Cannot determine current branch (detached HEAD?)")
    }
    pub fn actual(&self) -> Result<String> {
        self.branch()?;
        self.run(&["rev-parse", "--verify", "HEAD"])
    }
    pub fn expected(&self) -> Result<Option<String>> {
        let branch = self.branch()?;
        let branches = self.run(&["branch", "-a", "--format=%(refname)"])?;
        let merged = self.run(&["branch", "-a", "--contains", "HEAD", "--format=%(refname)"])?;
        let eligible = |name: &str| !name.ends_with(&branch) && !merged.lines().any(|m| m == name);
        if !branches.lines().any(eligible) {
            return Ok(None);
        }
        let mut oldest = None;
        for name in branches.lines() {
            // A branch with unrelated history has no merge base.
            let Ok(base) = self.run(&["merge-base", "HEAD", name]) else {
                continue;
            };
            let timestamp = self
                .run(&["log", "-1", "--format=%ct", &base])?
                .parse::<i64>()?;
            if oldest.as_ref().is_none_or(|(time, _)| timestamp < *time) {
                oldest = Some((timestamp, base))
            }
        }
        let Some((_, anchor)) = oldest else {
            return Ok(None);
        };
        // Use topological order, like git log --graph. Skip branches that already
        // contain HEAD and remote tracking copies of the current branch.
        let history = self.run(&["rev-list", "--topo-order", "-n", "300", "HEAD"])?;
        for hash in history.lines().skip(1) {
            let refs = self.run(&["branch", "-a", "--contains", hash, "--format=%(refname)"])?;
            if refs.lines().any(eligible)
                && (hash == anchor
                    || self
                        .run(&["merge-base", "--is-ancestor", &anchor, hash])
                        .is_ok())
            {
                return Ok(Some(hash.to_string()));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_commit_graphs() -> Result<()> {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("packages/reg-keygen-git-hash-plugin/test/fixtures");
        for entry in std::fs::read_dir(fixtures)? {
            let entry = entry?;
            let name = entry.file_name();
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let repo = tempfile::tempdir()?;
            for item in walkdir::WalkDir::new(&path) {
                let item = item?;
                let dest = repo
                    .path()
                    .join(".git")
                    .join(item.path().strip_prefix(&path)?);
                if item.file_type().is_dir() {
                    std::fs::create_dir_all(dest)?;
                } else {
                    std::fs::copy(item.path(), dest)?;
                }
            }
            let git = Git(repo.path());
            let expected = match name.to_str().unwrap() {
                "detached-head" => {
                    assert!(git.expected().is_err());
                    continue;
                }
                "no-commit" => {
                    assert!(git.actual().is_err());
                    continue;
                }
                "after-create-new-branch" | "master-two-commits" | "initial-commit" => None,
                "reg-suit-error-pattern" => Some("49d38a929ae3675a1c79216709c35884f0b78900".into()),
                _ => Some(git.run(&["rev-parse", "expected"])?),
            };
            assert_eq!(git.expected()?, expected, "{name:?}");
            assert_eq!(git.actual()?, git.run(&["rev-parse", "HEAD"])?);
        }
        Ok(())
    }
}
