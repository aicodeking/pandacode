//! A temporary Git checkout for tests of [`super`](crate::checkout_busy) and its callers: a main
//! repository with a linked worktree below `.claude/worktrees`, so identity and overlap rules see
//! the same layout as a real task worktree.
use std::path::PathBuf;

pub(crate) struct Checkout {
    pub(crate) root: PathBuf,
    pub(crate) pkg_a: PathBuf,
    pub(crate) pkg_b: PathBuf,
    pub(crate) nested: PathBuf,
}

impl Checkout {
    pub(crate) fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pandacode-test-checkout-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let pkg_a = root.join("pkg-a");
        let pkg_b = root.join("pkg-b");
        let nested = root.join(".claude/worktrees/x");
        let admin = root.join(".git/worktrees/x");
        for dir in [&pkg_a, &pkg_b, &nested, &admin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::write(nested.join(".git"), "gitdir: ../../../.git/worktrees/x\n").unwrap();
        Self {
            root,
            pkg_a,
            pkg_b,
            nested,
        }
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
