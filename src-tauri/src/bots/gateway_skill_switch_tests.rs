use super::*;

#[test]
fn bots_workspace_sync_skips_and_removes_skills_switched_off_for_the_session() {
    let root =
        std::env::temp_dir().join(format!("pandacode-bot-sync-{}", crate::storage::id()));
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let library = crate::skills::Library::new(root.join("library"), root.join("home"));
    let source = || crate::skills::Source {
        kind: "folder".into(),
        location: "x".into(),
        git_ref: None,
        commit: None,
    };
    for name in ["review", "keep"] {
        library
            .import(
                crate::skills::Kind::Skill,
                vec![(
                    "SKILL.md".into(),
                    format!("---\nname: {name}\ndescription: d\n---\nDo {name}.\n")
                        .into_bytes(),
                )],
                name,
                source(),
            )
            .unwrap();
    }
    let skills = ["review".to_string(), "keep".to_string()];
    // Synced while on, then switched off: the next sync removes it from the bot workspace.
    workspace_skills_with(&library, "claude", &workspace, &skills, &Default::default());
    let mut active = library.project_active("claude", &workspace);
    active.sort();
    assert_eq!(active, ["keep", "review"]);
    let off = std::collections::BTreeSet::from(["review".to_string()]);
    let (brief, skipped) = workspace_skills_with(&library, "claude", &workspace, &skills, &off);
    assert_eq!(library.project_active("claude", &workspace), ["keep"]);
    assert_eq!(skipped, ["review is off in Skills."]);
    assert!(
        brief.contains("installed in this checkout for you: keep.\n"),
        "{brief}"
    );
    // Prompt harnesses never inline it either.
    let (brief, _) = workspace_skills_with(&library, "kimi", &workspace, &skills, &off);
    assert!(
        brief.contains("Do keep.") && !brief.contains("Do review."),
        "{brief}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}
