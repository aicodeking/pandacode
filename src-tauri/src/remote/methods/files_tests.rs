use super::*;

#[test]
fn running_checkouts_match_literally_or_canonically() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-same-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir(&root).unwrap();
    let elsewhere = dir.join("other");
    std::fs::create_dir(&elsewhere).unwrap();
    assert!(crate::checkout_busy::any_same_checkout(&root, std::slice::from_ref(&root)));
    assert!(crate::checkout_busy::any_same_checkout(&root, &[elsewhere.clone(), root.join(".")]), "the same folder, spelled differently");
    assert!(!crate::checkout_busy::any_same_checkout(&root, &[elsewhere, dir.join("missing")]));
    assert!(!crate::checkout_busy::any_same_checkout(&root, &[]));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn parse(name: &str, params: Value) -> Result<Box<dyn Run>> {
    (super::super::find(name).unwrap().parse)(&params)
}

#[test]
fn every_files_method_is_read_only_view_but_write() {
    let write = super::super::find("files.write").unwrap();
    assert_eq!(write.access, Access::Full);
    assert!(!write.read_only);
    for method in METHODS.iter().filter(|m| m.name != "files.write") {
        assert_eq!(method.access, Access::View, "{}", method.name);
        assert!(method.read_only, "{}", method.name);
    }
}

/// Round 20: build-tool and sync-tool credentials, password databases, the legacy Docker
/// login and the `hub` CLI's token.
#[test]
fn round_20_secret_files_are_recognised() {
    for path in ["home/.m2/settings.xml", ".M2/Settings.xml", "gradle.properties", "app/Gradle.Properties", ".yarnrc", "pip.conf", ".config/pip/pip.conf", ".config/rclone/rclone.conf", "vault/Passwords.KDBX", ".dockercfg", ".config/hub", "home/.Config/Hub"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["settings.xml", "maven/settings.xml", "gradle.properties.md/readme", "docs/pip.md", "hub", "config/hub", "rclone.md", "kdbx.txt"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
}

#[test]
fn round_21_secret_files_are_recognised() {
    for path in [
        ".gemini/oauth_creds.json",
        "home/.Gemini/OAuth_Creds.json",
        ".qwen/oauth_creds.json",
        ".config/gcloud/legacy_credentials/me@example.com/adc.json",
        "gcloud/Legacy_Credentials/a/b/adc.json",
        ".azure/msal_token_cache.json",
        ".config/github-copilot/apps.json",
        ".netlify/config.json",
        "home/.wrangler/config/default.toml",
        ".wrangler/config/default.toml",
    ] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in [
        "oauth_creds.json",
        "gemini/oauth_creds.json",
        "src/adc.json",
        "gcloud/adc.json",
        "legacy_credentials/adc.json",
        "gcloud/legacy_credentials/readme.md",
        "apps.json",
        "copilot/apps.json",
        "netlify/config.json",
        "wrangler/config/default.toml",
        "config/default.toml",
        "x.wrangler/config/default.toml",
    ] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
}

#[test]
fn round_22_secret_files_are_recognised() {
    for path in [
        ".local/share/fish/fish_history",
        ".psql_history",
        "home/.MySQL_History",
        ".node_repl_history",
        ".sqlite_history",
        ".irb_history",
        ".huggingface/token",
        ".cache/huggingface/token",
        "Library/Application Support/ngrok/ngrok.yml",
        ".config/github-copilot/hosts.json",
        ".config/configstore/firebase-tools.json",
        ".config/stripe/config.toml",
        "home/.Fly/Config.yml",
    ] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["token", "src/token", "hosts.json", "copilot/hosts.json", "firebase-tools.json", "stripe/config.toml", "fly/config.yml", "config.yml", "history.md"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
}

/// Round 22: `/`, the home folder and its ancestors expose the home folder; a folder inside
/// it, a sibling and a folder elsewhere do not.
#[test]
fn a_home_rooted_project_is_full_only() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-home-{}", uuid::Uuid::new_v4().simple()));
    let home = dir.join("users/me");
    std::fs::create_dir_all(home.join("code/app")).unwrap();
    std::fs::create_dir_all(dir.join("users/meet")).unwrap();
    let home_ref = Some(home.as_path());
    assert!(exposes_home(Path::new("/"), home_ref));
    assert!(exposes_home(Path::new("/"), None), "the file system root needs no home to be refused");
    assert!(exposes_home(&home, home_ref));
    assert!(exposes_home(&home.join("code/.."), home_ref), "spelled with `..`");
    assert!(exposes_home(&dir.join("users"), home_ref));
    assert!(exposes_home(&dir, home_ref));
    assert!(!exposes_home(&home.join("code/app"), home_ref));
    assert!(!exposes_home(&dir.join("users/meet"), home_ref), "a sibling whose name starts with home's");
    assert!(!exposes_home(&home.join("code/app"), None));
    #[cfg(unix)]
    {
        let link = dir.join("link-to-home");
        std::os::unix::fs::symlink(&home, &link).unwrap();
        assert!(exposes_home(&link, home_ref), "a symlink to home");
    }
    assert!(allow_root(Path::new("/"), true).is_ok(), "Full may browse it");
    assert_eq!(allow_root(Path::new("/"), false).unwrap_err(), HOME_ROOT_REFUSED);
    // Round 23: PandaCode's app data folder, a folder holding it, or one inside it.
    let data = home.join("Library/Application Support/PandaCode");
    std::fs::create_dir_all(data.join("attachments/s1")).unwrap();
    let data_ref = Some(data.as_path());
    assert!(touches_app_data(&data, data_ref));
    assert!(touches_app_data(&home.join("Library"), data_ref), "a folder that holds it");
    assert!(touches_app_data(&data.join("attachments/s1"), data_ref), "a folder inside it");
    assert!(touches_app_data(&data.join("attachments/../attachments"), data_ref), "spelled with `..`");
    assert!(!touches_app_data(&home.join("code/app"), data_ref));
    assert!(!touches_app_data(&home.join("Library/Application Support/PandaCodeX"), data_ref), "a sibling whose name starts with it");
    assert!(!touches_app_data(&data, None), "no data folder known");
    #[cfg(unix)]
    {
        let link = dir.join("link-to-data");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        assert!(touches_app_data(&link, data_ref), "a symlink to it");
    }
    let source = include_str!("files.rs").replace("\r\n", "\n");
    let allow = &source[source.find("pub(crate) fn allow_root(").unwrap()..];
    assert!(allow[..allow.find("\n}\n").unwrap()].contains("touches_app_data(root, crate::secret_store::dir())"));
    std::fs::remove_dir_all(&dir).unwrap();
    // Every phone read path checks the root before reading.
    let source = include_str!("files.rs").replace("\r\n", "\n");
    for method in ["impl Run for List", "impl Run for Read", "impl Run for Search", "impl Run for Grep", "pub(crate) fn checked_image_data_url("] {
        let body = &source[source.find(method).unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        assert!(body.contains("allow_root(&root, full)?") || body.contains("allow_root(root, device_has_full)?"), "{method}");
    }
    let host = include_str!("../host.rs");
    let diff = &host[host.find("Call::Diff { session_id, path, staged } =>").unwrap()..];
    assert!(diff[..diff.find("Call::BotsList").unwrap()].contains("allow_root(&root, full)?"), "task.diff");
    let git = include_str!("git.rs").replace("\r\n", "\n");
    let turn = &git[git.find("impl Run for TurnDiff").unwrap()..];
    assert!(turn[..turn.find("\n}\n").unwrap()].contains("allow_root(root, full)?"), "turn.diff");
}

#[test]
fn secret_files_are_recognised_by_name() {
    for name in [".env", ".ENV", ".env.local", ".env.production", "server.pem", "tls.key", "id_rsa", "id_rsa.pub", "id_ed25519", ".npmrc", ".netrc", ".pypirc", "credentials.json", "credentials-prod.json", "cert.p12", "release.keystore", ".envrc", ".dev.vars", "credentials", ".git-credentials", ".pgpass", "prod.tfvars", ".htpasswd", "release.jks", "kubeconfig"] {
        assert!(is_secret_name(name), "{name}");
    }
    for path in [".aws/credentials", ".aws/config", "home/.AWS/config", "home/.kube/config", ".docker/config.json", "infra/prod.tfvars", ".envrc", "gcloud/application_default_credentials.json", "deploy/gcp-credentials.json", "keys/service-account.json", "service-account-prod.json"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["src/config", "app/config.json", ".kube/settings", "docker/config.json", "aws/config", "src/credentials.ts", "service.json"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
    for name in ["env.ts", "README.md", "keys.ts", "key.rs", "credentials.ts", "my.pem.txt", "package.json"] {
        assert!(!is_secret_name(name), "{name}");
    }
    for name in ["id_ecdsa", "id_ecdsa.pub", "id_dsa", "ID_DSA", "cert.pfx", "terraform.tfstate", "terraform.tfstate.backup", ".yarnrc.yml"] {
        assert!(is_secret_name(name), "{name}");
    }
    for path in [".ssh/known_hosts", "home/.ssh/config", "x/.SSH/keys/deploy", ".config/gh/hosts.yml", "gh/hosts.yml"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["ssh/config", "docs/ssh.md", "gh/config.yml", "hosts.yml", "my.ssh/readme", "terraform.tf", ".yarnrc.example"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
    // Round 8: GnuPG homes, Vault/S3/Boto tokens, tool auth files and VPN profiles.
    for path in [".gnupg/private-keys-v1.d/x.key", "home/.GnuPG/pubring.kbx", ".vault-token", "home/.s3cfg", ".boto", ".codex/auth.json", "vpn/office.ovpn", "VPN/Office.OVPN"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["gnupg/readme.md", "src/auth.json.ts", "docs/ovpn.md"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
    // Round 11: MCP configs, Claude's local settings and secrets.* files.
    for path in [".mcp.json", "app/.MCP.json", ".claude/settings.local.json", "x/.Claude/Settings.Local.json", "secrets.json", "config/secrets.yaml", "secrets.toml", "Secrets.yml"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["mcp.json", ".claude/settings.json", "claude/settings.local.json", "src/secrets.rs.md/readme", "secret.json", "docs/secrets"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
    // Round 12: stage env files and service-account keys.
    for path in ["prod.env", "config/Staging.ENV", "serviceAccountKey.json", "app/firebase-adminsdk-x1y2z.json", "my-app-service-account.json", "gcp-service-account-key.json"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["env.md", "src/env.ts", "prod.env.example.md/readme", "serviceAccount.md", "firebase.json", "service.json"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
    // Round 16: PandaConnect's own files, dot-credentials, signing keys and tool logins.
    for path in ["connect-secrets.json", "app/Connect-Grants.json", ".claude/.credentials.json", ".credentials.json", "credentials.toml", ".cargo/credentials.toml", "AuthKey_ABC123.p8", "server.ppk", "backup.tar.gpg", ".terraformrc", ".pypirc"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["connect.json", "grants.json", "credentials.md", "src/p8.rs", "gpg.md", "terraformrc.md"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
    // Round 17: MCP configs under other names, Claude's user config and shell histories.
    for path in [".cursor/mcp.json", "app/.Cursor/MCP.json", ".vscode/mcp.json", ".roo/mcp.json", ".gemini/settings.json", "home/.codex/config.toml", ".claude.json", "home/.Claude.json", ".zsh_history", ".bash_history", ".python_history"] {
        assert!(is_secret_path(Path::new(path)), "{path}");
    }
    for path in ["cursor/mcp.json", ".vscode/settings.json", ".gemini/config.json", ".codex/readme.md", "codex/config.toml", "claude.json", "zsh_history.md", "docs/history"] {
        assert!(!is_secret_path(Path::new(path)), "{path}");
    }
    assert!(glob_match("a*b*c", "axxbyyc") && !glob_match("a*b*c", "axxc") && glob_match("*", "") && !glob_match("ab", "abc"));
    assert_eq!(FULL_PROBE, "terminal.open");
    assert_eq!(super::super::find(FULL_PROBE).unwrap().access, Access::Full);
}

#[test]
fn files_write_needs_full_access_for_remote_tasks() {
    // A Full-scope phone with the host switch off must not plant hooks that run as the user.
    let source = include_str!("files.rs").replace("\r\n", "\n");
    let body = &source[source.find("impl Run for Write").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let gate = body.find("require_full_access_to(ctx.full_access, super::terminal::EDIT_FILES)?").expect("files.write checks Full access");
    assert!(gate < body.find("self.save(").unwrap(), "checked before writing");
    assert_eq!(super::super::terminal::require_full_access_to(false, super::super::terminal::EDIT_FILES).unwrap_err(), "Turn on Full access for remote tasks on this computer to edit files.");
}

#[test]
fn secret_files_need_full_access_even_through_a_symlink() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-secret-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join(".env"), "TOKEN=x").unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join(".env"), dir.join("src/config.txt")).unwrap();
    assert_eq!(allow_secret(&dir, ".env", false).unwrap_err(), SECRET_REFUSED);
    assert!(allow_secret(&dir, ".env", true).is_ok());
    assert!(allow_secret(&dir, "src/main.rs", false).is_ok());
    #[cfg(unix)]
    assert!(allow_secret(&dir, "src/config.txt", false).is_err(), "a symlink to a secret is a secret");
    let _ = std::fs::remove_dir_all(dir);
}

/// Round 12: a hard link to a file outside the project (say `~/.ssh/id_rsa`) carries no
/// secret name and no symlink, so remote reads and writes refuse any linked file.
#[test]
fn hard_linked_files_are_refused_for_reads_and_writes() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-hardlink-{}", uuid::Uuid::new_v4().simple()));
    let outside = std::env::temp_dir().join(format!("pandacode-files-outside-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("id_rsa"), "PRIVATE KEY").unwrap();
    std::fs::hard_link(outside.join("id_rsa"), dir.join("notes.txt")).unwrap();
    std::fs::hard_link(outside.join("id_rsa"), dir.join("notes.png")).unwrap();
    std::fs::write(dir.join("plain.txt"), "hello").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("notes.txt"), dir.join("via-link.txt")).unwrap();
    // The readers compare canonical paths (macOS temp dirs sit behind /var -> /private/var).
    let dir = dir.canonicalize().unwrap();
    assert_eq!(refuse_hard_link(&dir, "notes.txt").unwrap_err(), HARD_LINK_REFUSED);
    #[cfg(unix)]
    assert_eq!(refuse_hard_link(&dir, "via-link.txt").unwrap_err(), HARD_LINK_REFUSED, "a symlink to a linked file too");
    assert!(refuse_hard_link(&dir, "plain.txt").is_ok());
    assert!(refuse_hard_link(&dir, "missing.txt").is_ok(), "left to the reader's error");
    assert!(refuse_hard_link(&dir, ".").is_ok(), "folders have many links; only files are refused");
    assert!(crate::workspace::hard_linked(&dir.join("notes.txt")));
    assert!(!crate::workspace::hard_linked(&dir.join("plain.txt")));
    assert_eq!(
        read_text_checked(&dir, "notes.txt", true).unwrap_err(),
        HARD_LINK_REFUSED
    );
    assert_eq!(
        image_data_url_checked(&dir, "notes.png", true).unwrap_err(),
        HARD_LINK_REFUSED
    );
    assert_eq!(read_text_checked(&dir, "plain.txt", true).unwrap(), "hello");
    assert_eq!(
        read_text_checked(&dir, ".", true).unwrap_err(),
        TEXT_NOT_REGULAR
    );
    let hash = content_hash("PRIVATE KEY");
    assert_eq!(write_test_text(&dir, "notes.txt", "changed", &hash).unwrap_err(), HARD_LINK_REFUSED);
    assert_eq!(std::fs::read_to_string(outside.join("id_rsa")).unwrap(), "PRIVATE KEY", "nothing written");
    write_test_text(&dir, "plain.txt", "PRIVATE sample", &content_hash("hello")).unwrap();
    let source = include_str!("files.rs").replace("\r\n", "\n");
    for method in ["impl Run for Read", "fn checked_image_data_url"] {
        let body = &source[source.find(method).unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let gate = body.find("refuse_hard_link(").unwrap_or_else(|| panic!("{method} checks links"));
        assert!(gate < body.find("read_page(").or_else(|| body.find("image_data_url_checked(")).unwrap(), "{method}: before reading");
    }
    // files.grep: a hard link named notes.txt pointing outside the project is never returned.
    let found = crate::workspace::search_text_for_phone(&dir, "PRIVATE", true, false, false).unwrap();
    let paths: Vec<_> = found.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["plain.txt"]);
    let grep = &source[source.find("impl Run for Grep").unwrap()..];
    assert!(grep[..grep.find("\n}\n").unwrap()].contains("search_text_for_phone("), "files.grep searches as a phone");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(outside);
}

#[test]
fn targets_need_a_project_or_task_and_prefer_the_task() {
    assert_eq!(target_param(&json!({"projectId": "p1"})).unwrap(), Target::Project("p1".into()));
    assert_eq!(target_param(&json!({"projectId": "p1", "sessionId": "s1"})).unwrap(), Target::Task("s1".into()));
    assert!(target_param(&json!({})).is_err());
    assert!(target_param(&json!({"projectId": "has space"})).is_err());
    assert!(target_param(&json!({"sessionId": 4})).is_err());
}

#[test]
fn paths_never_leave_the_root_or_enter_git() {
    for path in ["../etc/passwd", "/etc/passwd", "src/../../x", ".git/config", "a/.git/HEAD", ""] {
        assert!(parse("files.read", json!({"projectId": "p", "path": path})).is_err(), "{path}");
        assert!(parse("files.list", json!({"projectId": "p", "path": path})).is_err(), "{path}");
    }
    assert!(parse("files.read", json!({"projectId": "p"})).is_err(), "read needs a path");
    assert!(parse("files.list", json!({"projectId": "p"})).is_ok(), "list defaults to the root");
    assert!(parse("files.read", json!({"projectId": "p", "path": "src/main.rs", "offset": 10})).is_ok());
    assert!(parse("files.read", json!({"projectId": "p", "path": "a", "offset": -1})).is_err());
    assert!(parse("files.image", json!({"projectId": "p", "path": "notes.txt"})).is_err());
    assert!(parse("files.image", json!({"projectId": "p", "path": "logo.PNG"})).is_ok());
}

#[test]
fn queries_are_bounded() {
    assert!(parse("files.search", json!({"projectId": "p", "query": ""})).is_err());
    assert!(parse("files.search", json!({"projectId": "p", "query": "x".repeat(513)})).is_err());
    assert!(parse("files.grep", json!({"projectId": "p", "query": "a\0b"})).is_err());
    assert!(parse("files.grep", json!({"projectId": "p", "query": "todo", "regex": "yes"})).is_err());
    assert!(parse("files.grep", json!({"projectId": "p", "query": "todo", "matchCase": true})).is_ok());
}

#[test]
fn text_pages_cover_the_file_on_line_and_char_boundaries() {
    let text = "é line\n".repeat(40_000);
    let mut offset = 0;
    let mut joined = String::new();
    loop {
        let page = text_page(&text, offset, READ_CHUNK).unwrap();
        assert!(page.to_string().len() <= PAGE_BUDGET);
        let chunk = page["text"].as_str().unwrap();
        assert!(chunk.ends_with('\n'));
        joined.push_str(chunk);
        offset += chunk.len();
        if page["done"] == true {
            break;
        }
    }
    assert_eq!(joined, text);
    assert!(text_page(&text, 1, READ_CHUNK).is_err(), "inside é");
    assert!(text_page(&text, text.len() + 1, READ_CHUNK).is_err());
}

#[test]
fn escaped_text_still_fits_the_budget() {
    let text = "\u{1}".repeat(READ_CHUNK * 2);
    let page = text_page(&text, 0, READ_CHUNK).unwrap();
    assert!(page.to_string().len() <= PAGE_BUDGET);
    assert_eq!(page["done"], false);
}

#[test]
fn data_pages_split_on_base64_quads() {
    let data = "QUJD".repeat(DATA_CHUNK / 2);
    let first = data_page("image/png", &data, 0).unwrap();
    assert_eq!(first["data"].as_str().unwrap().len(), DATA_CHUNK);
    assert_eq!(first["done"], false);
    let last = data_page("image/png", &data, DATA_CHUNK).unwrap();
    assert_eq!(last["done"], true);
    assert!(data_page("image/png", &data, 3).is_err());
    assert_eq!(split_data_url("data:image/png;base64,QUJD").unwrap(), ("image/png", "QUJD"));
    assert!(split_data_url("https://x").is_err());
}

#[test]
fn reads_and_lists_through_the_desktop_guards() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/a.txt"), "hello\n").unwrap();
    std::fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
    std::fs::write(dir.join("big.txt"), "x".repeat(200 * 1024)).unwrap();
    let root = dir.canonicalize().unwrap();
    let entries = crate::workspace::list_files(&root, None).unwrap();
    assert_eq!(entries[0].name, "src", "folders first");
    let error = crate::workspace::read_file(&root, "bin.dat".into()).unwrap_err();
    assert_eq!(unreadable("bin.dat", &error).unwrap()["kind"], "binary");
    let error = crate::workspace::read_file(&root, "big.txt".into()).unwrap_err();
    assert_eq!(unreadable("big.txt", &error).unwrap()["kind"], "tooLarge");
    assert!(unreadable("x", "No such file").is_none());
    #[cfg(unix)]
    {
        let outside = std::env::temp_dir().join(format!("pandacode-outside-{}", uuid::Uuid::new_v4()));
        std::fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape.txt")).unwrap();
        assert!(crate::workspace::read_file(&root, "escape.txt".into()).is_err(), "a link out of the root is refused");
        assert!(!crate::workspace::list_files(&root, None).unwrap().iter().any(|e| e.name == "escape.txt"));
        let _ = std::fs::remove_file(outside);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn symlinks_into_git_are_refused() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-git-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join(".git/config"), "[remote] url=secret").unwrap();
    std::fs::write(dir.join("src/a.txt"), "ok").unwrap();
    let root = dir.canonicalize().unwrap();
    std::os::unix::fs::symlink(root.join(".git/config"), root.join("config.txt")).unwrap();
    std::os::unix::fs::symlink(root.join(".git"), root.join("g")).unwrap();
    std::os::unix::fs::symlink(root.join("src/a.txt"), root.join("alias.txt")).unwrap();
    assert!(into_git(&root, "config.txt"));
    assert!(into_git(&root, "g"));
    assert!(into_git(&root, "g/config"));
    assert!(outside_git(&root, "g/config").is_err());
    assert!(!into_git(&root, "alias.txt"));
    assert!(!into_git(&root, "src/a.txt"));
    assert!(!into_git(&root, "missing.txt"), "unresolvable paths are left to the readers");
    assert!(outside_git(&root, "src/a.txt").is_ok());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn grep_results_are_bounded() {
    let files: Vec<Value> = (0..5).map(|i| json!({"path": format!("f{i}"), "matches": (0..10).map(|line| json!({"line": line, "text": "x", "ranges": [[0, 1]]})).collect::<Vec<_>>()})).collect();
    let bounded = bound_grep(json!({"files": files, "truncated": false}), 3, 25);
    let files = bounded["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(files[2]["matches"].as_array().unwrap().len(), 5);
    assert_eq!(bounded["truncated"], true);
}

#[test]
fn write_params_are_checked() {
    let hash = content_hash("x");
    let ok = json!({"projectId": "p", "path": "src/a.txt", "text": "", "baseHash": hash});
    assert!(parse("files.write", ok.clone()).is_ok(), "empty text is fine");
    let with = |key: &str, value: Value| {
        let mut p = ok.clone();
        p[key] = value;
        parse("files.write", p)
    };
    for path in ["../x", ".git/config", "/etc/hosts", ""] {
        assert!(with("path", json!(path)).is_err(), "{path}");
    }
    assert!(with("text", json!("a\0b")).is_err());
    assert!(with("text", json!("x".repeat(WRITE_LIMIT + 1))).is_err());
    assert!(with("text", json!(4)).is_err());
    assert!(with("baseHash", json!("abc")).is_err());
    assert!(with("baseHash", json!(hash.to_uppercase())).is_err());
    assert!(with("baseHash", Value::Null).is_err());
    assert!(parse("files.write", json!({"path": "a", "text": "", "baseHash": hash})).is_err(), "needs a target");
    assert_eq!(content_hash("hello"), "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
}

#[test]
fn writes_need_the_current_hash_and_a_text_file() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-write-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join("src/a.txt"), "one\n").unwrap();
    std::fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
    std::fs::write(dir.join("big.txt"), "x".repeat(200 * 1024)).unwrap();
    std::fs::write(dir.join(".git/config"), "[core]").unwrap();
    let root = dir.canonicalize().unwrap();
    let page = read_page(&root, "src/a.txt".into(), 0, false).unwrap();
    let base = page["hash"].as_str().unwrap().to_owned();
    assert_eq!(base, content_hash("one\n"));
    let saved = write_test_text(&root, "src/a.txt", "two\n", &base).unwrap();
    assert_eq!(std::fs::read_to_string(root.join("src/a.txt")).unwrap(), "two\n");
    assert_eq!(saved["hash"], content_hash("two\n"));
    assert_eq!(write_test_text(&root, "src/a.txt", "three\n", &base).unwrap_err(), WRITE_CONFLICT, "a stale base is a conflict");
    // Round 7: the same save retried after its reply was lost succeeds instead of conflicting.
    let retried = write_test_text(&root, "src/a.txt", "two\n", &base).unwrap();
    assert_eq!(retried, saved, "a retry answers as the save that landed");
    assert_eq!(std::fs::read_to_string(root.join("src/a.txt")).unwrap(), "two\n");
    assert!(write_test_text(&root, "bin.dat", "x", &content_hash("")).unwrap_err().contains("text"));
    assert!(write_test_text(&root, "big.txt", "x", &content_hash("")).unwrap_err().contains("large"));
    assert!(write_test_text(&root, "missing.txt", "x", &content_hash("")).is_err(), "only existing files");
    assert!(!std::fs::read_dir(root.join("src")).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join(".git/config"), root.join("config.txt")).unwrap();
        assert!(write_test_text(&root, "config.txt", "x", &content_hash("[core]")).is_err(), "a link into .git");
        let outside = std::env::temp_dir().join(format!("pandacode-write-outside-{}", uuid::Uuid::new_v4().simple()));
        std::fs::write(&outside, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape.txt")).unwrap();
        assert_eq!(write_test_text(&root, "escape.txt", "x", &content_hash("keep")).unwrap_err(), "That file is not available.");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        std::fs::remove_file(&outside).unwrap();
        assert_eq!(write_test_text(&root, "escape.txt", "x", &content_hash("keep")).unwrap_err(), "That file is not available.");
        std::fs::write(root.join(".env"), "TOKEN=x").unwrap();
        assert_eq!(allow_secret(&root, ".env", false).unwrap_err(), SECRET_REFUSED);
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn write_test_text(root: &Path, path: &str, text: &str, base_hash: &str) -> Result<Value> {
    let file = canonical_write_file(root, path)?;
    let checkout = file_checkout_identity(&file)?;
    write_text(root, path, text, base_hash, true, &checkout)
}

#[test]
fn home_is_shortened() {
    if let Ok(home) = std::env::var("HOME") {
        assert_eq!(display_path(&format!("{home}/code/app")), "~/code/app");
        assert_eq!(display_path(&home), "~");
        assert_eq!(display_path(&format!("{home}x/app")), "app", "a sibling of home is outside it");
    }
    // Round 20: outside the home folder only the folder's name goes to the phone.
    assert_eq!(display_path("/Volumes/Work Disk/clients/acme"), "acme");
    assert_eq!(display_path("/opt/src/app/"), "app");
    assert_eq!(display_path("/"), "");
}

/// Round 15: `task.workspaceImage` (host.rs) and `files.image` both read through
/// `checked_image_data_url`, so a symlinked secret, a symlink into `.git` and a hard link
/// are refused before any bytes are read.
#[cfg(unix)]
#[test]
fn workspace_images_refuse_secrets_git_and_hard_links() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-image-{}", uuid::Uuid::new_v4().simple()));
    let outside = std::env::temp_dir().join(format!("pandacode-files-image-out-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(dir.join(".env"), "TOKEN=secret").unwrap();
    std::fs::write(dir.join(".git/config"), "[remote]").unwrap();
    std::fs::write(dir.join("plain.png"), "png-bytes").unwrap();
    std::fs::write(outside.join("id_rsa"), "PRIVATE KEY").unwrap();
    std::os::unix::fs::symlink(".env", dir.join("logo.png")).unwrap();
    std::os::unix::fs::symlink(".git/config", dir.join("git.png")).unwrap();
    std::fs::hard_link(outside.join("id_rsa"), dir.join("key.png")).unwrap();
    let dir = dir.canonicalize().unwrap();
    assert_eq!(checked_image_data_url(&dir, "logo.png", false).unwrap_err(), SECRET_REFUSED);
    assert_eq!(checked_image_data_url(&dir, "git.png", true).unwrap_err(), "That file is not available.");
    assert_eq!(checked_image_data_url(&dir, "key.png", true).unwrap_err(), HARD_LINK_REFUSED);
    assert!(checked_image_data_url(&dir, "plain.png", false).unwrap().starts_with("data:image/png;base64,"));
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(outside);
}

/// Round 15: every remote `image_data_url` read goes through the gated helper.
#[test]
fn remote_image_reads_go_through_the_checked_helper() {
    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/remote"), &mut files);
    assert!(files.len() > 5, "found the remote sources");
    let helper = "pub(crate) fn checked_image_data_url(";
    let needle = ["image", "_data_url("].concat();
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        let source = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        for (at, _) in source.match_indices(&needle) {
            let allowed = source[..at].ends_with("checked_") || source[..at].rfind(helper).is_some_and(|start| !source[start..at].contains("\n}\n"));
            assert!(allowed, "{}: image_data_url must go through checked_image_data_url", file.display());
        }
    }
    let host = include_str!("../host.rs").replace("\r\n", "\n");
    let arm = &host[host.find("Call::WorkspaceImage { session_id, path, variant, offset } =>").unwrap()..];
    assert!(arm[..arm.find("\n        }\n").unwrap()].contains("checked_image_data_url(&root, &path, full)"), "task.workspaceImage uses the helper");
}
/// Round 16: `files.read`, `files.image` (and `task.workspaceImage`) open the resolved target
/// once and check the handle, so the reply comes from the file the checks saw.
#[cfg(unix)]
#[test]
fn reads_come_from_one_checked_handle() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-handle-{}", uuid::Uuid::new_v4().simple()));
    let outside = std::env::temp_dir().join(format!("pandacode-files-handle-out-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(dir.join("src/a.txt"), "hello\n").unwrap();
    std::fs::write(dir.join("logo.png"), "png-bytes").unwrap();
    std::fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
    std::fs::write(dir.join("latin1.txt"), [0xffu8, 0xfe]).unwrap();
    std::fs::write(dir.join("big.txt"), "x".repeat(200 * 1024)).unwrap();
    std::fs::write(dir.join(".env"), "TOKEN=1").unwrap();
    std::fs::write(dir.join(".git/config"), "[core]").unwrap();
    std::fs::write(outside.join("id_rsa"), "PRIVATE KEY").unwrap();
    std::fs::write(outside.join("pic.png"), "outside").unwrap();
    std::fs::hard_link(outside.join("id_rsa"), dir.join("linked.txt")).unwrap();
    std::os::unix::fs::symlink(outside.join("id_rsa"), dir.join("escape.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("out")).unwrap();
    std::os::unix::fs::symlink("src/a.txt", dir.join("inside.txt")).unwrap();
    std::os::unix::fs::symlink(".env", dir.join("env.txt")).unwrap();
    std::os::unix::fs::symlink(".git/config", dir.join("git.txt")).unwrap();
    let root = dir.canonicalize().unwrap();
    assert_eq!(read_text_checked(&root, "src/a.txt", false).unwrap(), "hello\n");
    assert_eq!(read_text_checked(&root, "inside.txt", false).unwrap(), "hello\n", "an in-project link still reads");
    assert_eq!(read_text_checked(&root, "escape.txt", true).unwrap_err(), "Symlink points outside the project");
    assert_eq!(read_text_checked(&root, "out/id_rsa", true).unwrap_err(), "Symlink points outside the project", "a linked folder");
    assert_eq!(read_text_checked(&root, "linked.txt", true).unwrap_err(), HARD_LINK_REFUSED);
    assert_eq!(read_text_checked(&root, "env.txt", false).unwrap_err(), SECRET_REFUSED, "rechecked on the resolved target");
    assert_eq!(read_text_checked(&root, "env.txt", true).unwrap(), "TOKEN=1");
    assert_eq!(read_text_checked(&root, "git.txt", true).unwrap_err(), "That file is not available.");
    assert_eq!(read_text_checked(&root, "src", true).unwrap_err(), TEXT_NOT_REGULAR);
    assert_eq!(read_text_checked(&root, "big.txt", true).unwrap_err(), TEXT_TOO_LARGE);
    assert_eq!(unreadable("bin.dat", &read_text_checked(&root, "bin.dat", true).unwrap_err()).unwrap()["kind"], "binary");
    assert_eq!(unreadable("latin1.txt", &read_text_checked(&root, "latin1.txt", true).unwrap_err()).unwrap()["kind"], "binary");
    assert!(read_text_checked(&root, "missing.txt", true).is_err());
    let page = read_page(&root, "src/a.txt".into(), 0, false).unwrap();
    assert_eq!((page["text"].as_str(), page["hash"].as_str()), (Some("hello\n"), Some(content_hash("hello\n").as_str())));
    assert_eq!(read_page(&root, "big.txt".into(), 0, true).unwrap()["kind"], "tooLarge", "reply shapes unchanged");
    let url = image_data_url_checked(&root, "logo.png", false).unwrap();
    assert_eq!(url, format!("data:image/png;base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b"png-bytes")));
    assert_eq!(image_data_url_checked(&root, "out/pic.png", true).unwrap_err(), "Symlink points outside the project");
    assert_eq!(image_data_url_checked(&root, "src/a.txt", true).unwrap_err(), "Only PNG, JPEG, GIF, WebP and SVG images can be shown");
    // The handle check itself: a FIFO is refused before it is opened, and a file whose inode
    // differs from the one checked (a swap between check and open) is refused.
    let fifo = root.join("pipe.png");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    assert_eq!(image_data_url_checked(&root, "pipe.png", true).unwrap_err(), IMAGE_UNAVAILABLE);
    let a = std::fs::metadata(root.join("src/a.txt")).unwrap();
    let b = std::fs::metadata(root.join("logo.png")).unwrap();
    assert!(same_file(&a, &a) && !same_file(&a, &b));
    assert!(open_no_follow(&root.join("escape.txt")).is_err(), "the final component is never followed");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(outside);
}

fn test_state(store: crate::storage::Store) -> AppState {
    AppState {
        store: std::sync::Arc::new(std::sync::Mutex::new(store)),
        agents: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        terminals: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        shutdown: std::sync::atomic::AtomicU8::new(0),
    }
}

#[tokio::test]
async fn pending_exit_marks_shared_checkout_busy_for_sibling_session() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-pending-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    let elsewhere = dir.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let first = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);
    let sibling_root = task_root(&state, &sibling.id).await.unwrap();

    assert!(!running_in_state(&state, &sibling_root).await.unwrap());
    let hold = crate::providers::hold_exit_for_test(&first.id);
    assert!(running_in_state(&state, &sibling_root).await.unwrap(), "sibling session checkout must report busy while an exit is pending");
    assert!(!running_in_state(&state, &elsewhere).await.unwrap(), "unrelated checkout must remain free");
    drop(hold);
    crate::providers::await_exit(&first.id).await.unwrap();
    assert!(!running_in_state(&state, &sibling_root).await.unwrap(), "checkout must be free once the pending exit finishes");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn pending_exit_with_cwd_marks_checkout_busy_without_persisted_task() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-cwd-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    let elsewhere = dir.join("other");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let state = test_state(store);
    let ephemeral = format!("ephemeral-exit-{}", uuid::Uuid::new_v4().simple());

    assert!(!running_in_state(&state, &root).await.unwrap());
    let hold = crate::providers::hold_exit_in_cwd_for_test(&ephemeral, root.clone());
    assert!(running_in_state(&state, &root).await.unwrap(), "recorded cwd must mark checkout busy even without a persisted task");
    assert!(running_in_state(&state, &root.join(".")).await.unwrap(), "canonical path spelling must also match");
    assert!(!running_in_state(&state, &elsewhere).await.unwrap(), "unrelated checkout must stay free");
    drop(hold);
    crate::providers::await_exit(&ephemeral).await.unwrap();
    assert!(!running_in_state(&state, &root).await.unwrap(), "checkout must clear once the pending exit ends");
    let _ = std::fs::remove_dir_all(dir);
}

/// The phone's refusal goes through the one shared matcher: a running agent in the checkout
/// (any spelling) counts unless excluded, and a nested worktree's exit holds only that worktree.
#[tokio::test]
async fn running_in_state_excluding_uses_the_shared_checkout_matcher() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-shared-{}", uuid::Uuid::new_v4().simple()));
    let main = dir.join("main");
    let nested = main.join(".claude").join("worktrees").join("x");
    let admin = main.join(".git").join("worktrees").join("x");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::write(nested.join(".git"), "gitdir: ../../../.git/worktrees/x\n").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&main).unwrap();
    let session = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);

    let (input, _receiver) = tokio::sync::mpsc::unbounded_channel();
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.agents.lock().unwrap().insert(session.id.clone(), crate::RunningAgent::new(input, stopped));
    assert!(running_in_state_excluding(&state, &main, None).await.unwrap(), "an agent running in the checkout");
    assert!(running_in_state_excluding(&state, &main.join("."), None).await.unwrap(), "the same checkout, spelled differently");
    assert!(!running_in_state_excluding(&state, &main, Some(&session.id)).await.unwrap(), "the excluded session's own run");
    assert!(!running_in_state_excluding(&state, &nested, None).await.unwrap(), "the main checkout is not inside its nested worktree");
    state.agents.lock().unwrap().remove(&session.id);

    let ephemeral = format!("ephemeral-nested-{}", uuid::Uuid::new_v4().simple());
    let hold = crate::providers::hold_exit_in_cwd_for_test(&ephemeral, nested.join("src"));
    assert!(running_in_state_excluding(&state, &nested, None).await.unwrap(), "an exit inside the nested worktree holds it");
    assert!(!running_in_state_excluding(&state, &main, None).await.unwrap(), "but not the main checkout around it");
    assert!(!running_in_state_excluding(&state, &nested, Some(&ephemeral)).await.unwrap());
    drop(hold);
    crate::providers::await_exit(&ephemeral).await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn running_in_state_excluding_skips_excluded_session_but_catches_others() {
    let dir = std::env::temp_dir().join(format!("pandacode-files-excl-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let first = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);

    let hold_first = crate::providers::hold_exit_for_test(&first.id);
    assert!(running_in_state(&state, &root).await.unwrap());
    assert!(!running_in_state_excluding(&state, &root, Some(&first.id)).await.unwrap(), "excluded session's own pending exit is ignored");
    assert!(running_in_state_excluding(&state, &root, Some(&sibling.id)).await.unwrap(), "other session's pending exit still marks busy");

    let hold_sibling = crate::providers::hold_exit_for_test(&sibling.id);
    assert!(running_in_state_excluding(&state, &root, Some(&first.id)).await.unwrap(), "sibling pending exit still marks busy when first is excluded");
    drop(hold_sibling);
    crate::providers::await_exit(&sibling.id).await.unwrap();
    drop(hold_first);
    crate::providers::await_exit(&first.id).await.unwrap();
    assert!(!running_in_state_excluding(&state, &root, Some(&first.id)).await.unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn write_nested_checkout_refuses_its_agent_or_reservation_and_saves_when_idle() {
    use crate::checkout_busy::checkout_reserved;

    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let path = ".claude/worktrees/x/notes.txt";
    let file = checkout.root.join(path);
    std::fs::write(&file, "before").unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let nested_task = store.create_worktree_session_on(&task, &checkout.nested, Some("next")).unwrap();
    let state = test_state(store);
    let save = || Write {
        target: Target::Task(task.id.clone()),
        path: path.into(),
        text: "after".into(),
        base_hash: content_hash("before"),
    }.save(&state, true);

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(nested_task.id.clone(), crate::RunningAgent::new(tx, Default::default()));
    assert!(!running_in_state(&state, &checkout.root).await.unwrap());
    assert_eq!(save().await.unwrap_err(), WRITE_RUNNING);
    state.agents.lock().unwrap().remove(&nested_task.id);

    let occupied = reserve_idle_checkouts(&state, vec![checkout.nested.clone()], "busy").await.unwrap();
    assert_eq!(save().await.unwrap_err(), WRITE_RUNNING);
    assert!(!checkout_reserved(&state.agents, &checkout.root), "no partial reservation");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
    drop(occupied);

    assert_eq!(save().await.unwrap()["hash"], content_hash("after"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
    assert!(!checkout_reserved(&state.agents, &checkout.root));
    assert!(!checkout_reserved(&state.agents, &checkout.nested));
}

#[cfg(unix)]
#[tokio::test]
async fn write_revalidates_a_file_link_moved_to_another_checkout() {
    use crate::checkout_busy::checkout_reserved;
    use std::os::unix::fs::symlink;

    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let main_file = checkout.root.join("main.txt");
    let nested_file = checkout.nested.join("nested.txt");
    let link = checkout.root.join("note.txt");
    for file in [&main_file, &nested_file] {
        std::fs::write(file, "before").unwrap();
    }
    symlink(&main_file, &link).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let state = test_state(store);
    let target = Target::Project(project.id);
    let mut attempts = 0;
    let (root, file_checkout, reservation) = reserve_current_target_checkout(&state, &target, "note.txt", |checkouts| {
        attempts += 1;
        if attempts == 1 {
            assert_eq!(checkouts.len(), 1);
            std::fs::remove_file(&link).unwrap();
            symlink(&nested_file, &link).unwrap();
        } else {
            assert_eq!(checkouts.len(), 2);
            assert!(!checkout_reserved(&state.agents, &checkout.root));
        }
        reserve_idle_checkouts(&state, checkouts, WRITE_RUNNING)
    }).await.unwrap();

    assert_eq!(attempts, 2);
    assert!(checkout_reserved(&state.agents, &checkout.root));
    assert!(checkout_reserved(&state.agents, &checkout.nested));
    std::fs::remove_file(&link).unwrap();
    symlink(&main_file, &link).unwrap();
    let refused = write_text(&root, "note.txt", "after", &content_hash("before"), true, &file_checkout).unwrap_err();
    assert_eq!(refused, "This file's checkout changed while saving. Try again.");
    assert_eq!(std::fs::read_to_string(&main_file).unwrap(), "before");
    assert_eq!(std::fs::read_to_string(&nested_file).unwrap(), "before");
    drop(reservation);
}

#[tokio::test]
async fn write_reservation_follows_a_task_moved_to_a_worktree() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);
    let main = checkout.root.canonicalize().unwrap();
    let worktree = checkout.nested.canonicalize().unwrap();
    for root in [&main, &worktree] {
        std::fs::write(root.join("notes.txt"), "before").unwrap();
    }
    let mut attempts = 0;

    let (root, file_checkout, reservation) = reserve_current_target_checkout(&state, &Target::Task(task.id.clone()), "notes.txt", |roots| {
        attempts += 1;
        if attempts == 1 {
            assert_eq!(roots.as_slice(), std::slice::from_ref(&main));
            state.store.lock().unwrap().attach_worktree(&task.id, &worktree, "pandacode/x").unwrap();
        } else {
            assert_eq!(roots.as_slice(), std::slice::from_ref(&worktree));
            assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &main));
        }
        reserve_idle_checkouts(&state, roots, WRITE_RUNNING)
    })
    .await
    .unwrap();

    assert_eq!(attempts, 2);
    assert_eq!(root, worktree);
    assert_eq!(file_checkout, worktree);
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &worktree));
    drop(reservation);
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &worktree));
}

#[tokio::test]
async fn write_reservation_releases_every_checkout_when_the_task_keeps_moving() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout.root).unwrap();
    let task = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let state = test_state(store);
    let main = checkout.root.canonicalize().unwrap();
    let worktree = checkout.nested.canonicalize().unwrap();
    for root in [&main, &worktree] {
        std::fs::write(root.join("notes.txt"), "before").unwrap();
    }
    let worktree_path = worktree.to_string_lossy();
    let mut attempts = 0;

    let result = reserve_current_target_checkout(&state, &Target::Task(task.id.clone()), "notes.txt", |roots| {
        attempts += 1;
        let next = if roots[0] == main { Some(worktree_path.as_ref()) } else { None };
        state.store.lock().unwrap().db.execute(
            "UPDATE sessions SET worktree_path=?2 WHERE id=?1",
            rusqlite::params![task.id, next],
        ).unwrap();
        reserve_idle_checkouts(&state, roots, WRITE_RUNNING)
    })
    .await;

    assert_eq!(attempts, 4);
    assert_eq!(result.err().as_deref(), Some("This task's checkout changed while saving. Try again."));
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &main));
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &worktree));
}

#[tokio::test]
async fn checkout_reservation_blocks_files_write_and_write_reservation_blocks_checkout_reserved() {
    let checkout = crate::checkout_busy::test_support::Checkout::new();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let state = test_state(store);

    let desktop_res = crate::checkout_busy::reserve_idle_checkouts(
        &state,
        vec![checkout.pkg_a.clone()],
        "busy",
    )
    .await
    .unwrap();
    assert!(running_in_state(&state, &checkout.pkg_a).await.unwrap());
    assert!(running_in_state(&state, &checkout.pkg_b).await.unwrap(), "sibling subfolder shares the Git checkout");
    assert!(running_in_state(&state, &checkout.root).await.unwrap());
    assert!(!running_in_state(&state, &checkout.nested).await.unwrap(), "nested linked worktree is independent");
    assert_eq!(
        crate::checkout_busy::reserve_idle_checkouts(&state, vec![checkout.pkg_b.clone()], WRITE_RUNNING)
            .await
            .err()
            .as_deref(),
        Some(WRITE_RUNNING),
    );
    drop(desktop_res);

    assert!(!running_in_state(&state, &checkout.pkg_a).await.unwrap());
    let write_res = crate::checkout_busy::reserve_idle_checkouts(
        &state,
        vec![checkout.pkg_a.clone()],
        WRITE_RUNNING,
    )
    .await
    .unwrap();
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &checkout.pkg_a));
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &checkout.pkg_b));
    assert!(crate::checkout_busy::checkout_reserved(&state.agents, &checkout.root));
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &checkout.nested));
    drop(write_res);
    assert!(!crate::checkout_busy::checkout_reserved(&state.agents, &checkout.pkg_a));

    // Write::save revalidates the checkout and moves the reservation into `blocking`.
    let source = include_str!("files.rs").replace("\r\n", "\n");
    let body = &source[source.find("impl Write {").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let revalidate = body.find("reserve_current_target_checkout(").unwrap();
    let reserve = body.find("reserve_idle_checkouts(").unwrap();
    let blocking = body.find("crate::blocking(move ||").unwrap();
    let hold = body[blocking..].find("let _reservation = reservation;").unwrap();
    let write = body[blocking..].find("write_text(").unwrap();
    assert!(revalidate < reserve && reserve < blocking && hold < write);
}
