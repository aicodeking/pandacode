use super::authorize::*;
use super::budgets::*;
use super::reply::*;
use super::writes::*;
use super::*;
use super::super::full_access_off;
use crate::design::ConnectAccess;
use crate::storage::Store;
use std::path::PathBuf;
use std::sync::Mutex;

mod comment_params;
mod comment_writes;
mod full_access_gate;
mod phone_access;

#[test]
fn design_changed_payload_names_the_project_for_tasks_and_projects() {
    let task = Target::Task("s1".into());
    assert_eq!(
        changed_payload(&task, Some("p1")),
        json!({"projectId": "p1", "sessionId": "s1", "kind": "comments"})
    );
    assert_eq!(
        changed_payload(&task, None),
        json!({"sessionId": "s1", "kind": "comments"})
    );
    let project = Target::Project("p2".into());
    assert_eq!(
        changed_payload(&project, None),
        json!({"projectId": "p2", "kind": "comments"})
    );
    assert_eq!(
        changed_payload(&project, Some("ignored")),
        json!({"projectId": "p2", "kind": "comments"})
    );
    // Connect events never claim the Studio's `origin`.
    assert!(changed_payload(&task, Some("p1")).get("origin").is_none());
}

#[test]
fn design_read_replies_include_the_stored_archived_state() {
    let dir =
        std::env::temp_dir().join(format!("pandacode-design-archive-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let live = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let archived = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    store
        .update(&archived.id, None, Some(true), None, None, None)
        .unwrap();
    let preview = preview::Image {
        data: std::sync::Arc::new("AAAA".into()),
        key: "key".into(),
        checkout_id: "checkout".into(),
        modified: 12,
        render_revision: "revision".into(),
        elements: Default::default(),
    };
    for (target, expected) in [
        (Target::Task(archived.id), true),
        (Target::Task(live.id), false),
        (Target::Project(project.id), false),
    ] {
        let read = || stored_from(&store, &target).unwrap().1;
        for reply in [
            read().reply(true, list_payload),
            read().reply(true, |root| comments_on(root, None, &Listing::default())),
            read().reply(true, |_| preview_page(&preview, 0)),
        ] {
            assert_eq!(reply.unwrap()["archived"], json!(expected));
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn design_preview_pages_report_the_rendered_pixel_size() {
    // A 1x1 PNG: the first page carries width and height, later pages and non-PNGs do not.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    let image = |data: &str| preview::Image {
        data: std::sync::Arc::new(data.into()),
        key: "key".into(),
        checkout_id: "checkout".into(),
        modified: 1,
        render_revision: "revision".into(),
        elements: Default::default(),
    };
    let first = preview_page(&image(png), 0).unwrap();
    assert_eq!((first["width"].clone(), first["height"].clone()), (json!(1), json!(1)));
    assert!(preview_page(&image(png), 4).unwrap().get("width").is_none());
    assert!(preview_page(&image("AAAA"), 0).unwrap().get("width").is_none());
    assert_eq!(png_size(png), Some((1, 1)));
}

#[test]
fn design_preview_first_page_carries_the_hit_map() {
    use canvas::screenshot::MAX_PREVIEW_ELEMENTS;
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    let raw = json!([["a", "Start free", "start-free", ["btn", "primary"], 1, 2, 30, 40], ["h1", "Welcome", "", [], 0, 0, 1, 1]]);
    let elements = canvas::screenshot::parse_hit_map(&raw, 390, 800);
    assert_eq!(elements.len(), 2);
    let image = preview::Image {
        data: std::sync::Arc::new(png.into()),
        key: "key".into(),
        checkout_id: "checkout".into(),
        modified: 1,
        render_revision: "revision".into(),
        elements: std::sync::Arc::new(elements),
    };
    let first = preview_page(&image, 0).unwrap();
    // The shape `cleanElements` in mobile/src/connect/api/design.ts reads: `id` and
    // `classes` are additive, omitted when the element has none.
    assert_eq!(
        first["elements"],
        json!([
            {"tag": "a", "label": "Start free", "id": "start-free", "classes": ["btn", "primary"],
                "bbox": {"x": 1.0, "y": 2.0, "width": 30.0, "height": 40.0}},
            {"tag": "h1", "label": "Welcome", "bbox": {"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0}},
        ])
    );
    // Later pages and renders without named elements carry none.
    assert!(first.get("elementsTruncated").is_none());
    assert!(preview_page(&image, 4).unwrap().get("elements").is_none());
    let bare = preview::Image { elements: Default::default(), ..image };
    assert!(preview_page(&bare, 0).unwrap().get("elements").is_none());
    // The cap matches the phone's.
    assert_eq!(MAX_PREVIEW_ELEMENTS, 2000);
}

#[test]
fn design_preview_maximum_utf8_hit_map_fits_sealed_frames() {
    use crate::remote::{crypto, socket::MAX_FRAME};
    use super::super::files::DATA_CHUNK;
    let count = canvas::screenshot::MAX_PREVIEW_ELEMENTS;
    let label = "\u{20000}".repeat(120); // A four-byte CJK ideograph.
    let rows: Vec<_> = (0..count)
        .map(|i| json!(["button", label, "", [], i, 0, 10, 10]))
        .collect();
    let elements = canvas::screenshot::parse_hit_map(&json!(rows), 3840, 1800);
    assert_eq!(elements.len(), count);
    assert_eq!(elements[0].label.len(), 480);
    let mut data = String::from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB"); // PNG signature and IHDR size.
    data.push_str(&"QUJD".repeat(DATA_CHUNK / 2 + 1));
    let image = preview::Image {
        data: data.into(),
        key: "a".repeat(64),
        checkout_id: "b".repeat(64),
        modified: u64::MAX,
        render_revision: "c".repeat(64),
        elements: elements.into(),
    };
    let id = "\\".repeat(200);
    let mut offset = 0;
    loop {
        let mut page = preview_page(&image, offset).unwrap();
        let chunk = page["data"].as_str().unwrap();
        assert_eq!(chunk, &image.data[offset..(offset + DATA_CHUNK).min(image.data.len())]);
        if offset == 0 {
            assert_eq!(page["width"], 1);
            assert_eq!(page["height"], 1);
            assert_eq!(page["elementsTruncated"], true);
            let kept = page["elements"].as_array().unwrap().len();
            assert!(kept > 0 && kept < count);
            assert_eq!(page["elements"], json!(&image.elements[..kept]));
        } else {
            assert!(page.get("elements").is_none());
            assert!(page.get("elementsTruncated").is_none());
        }
        offset += chunk.len();
        let done = page["done"] == true;
        page["archived"] = json!(false);
        let response = json!({
            "type": "res", "id": id, "ok": true, "result": page,
            "ts": i64::MAX, "nonce": "0".repeat(32),
        });
        let to = "d".repeat(200);
        let body = crypto::seal(&[0; 32], "host", &to, response.to_string().as_bytes()).unwrap();
        let bytes = json!({"to": to, "ref": id, "body": body}).to_string().len();
        assert!(bytes < MAX_FRAME, "sealed frame is {bytes} bytes");
        if done {
            break;
        }
    }
    assert_eq!(offset, image.data.len());
}

#[test]
fn design_read_pages_refuse_a_board_written_between_pages() {
    let dir =
        std::env::temp_dir().join(format!("pandacode-design-pages-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".pandacode/design")).unwrap();
    let root = dir.canonicalize().unwrap();
    let board = root.join(".pandacode/design/home.html");
    std::fs::write(&board, "<p>first</p>\n".repeat(READ_CHUNK / 4)).unwrap();
    let page = |offset, revision: Option<&str>| {
        read_page(&canvas::read_paged_snapshot(&root, "home.html")?, offset, revision)
    };
    let first = page(0, None).unwrap();
    assert_eq!(first["done"], false);
    let revision = first["revision"].as_str().unwrap().to_owned();
    let offset = first["text"].as_str().unwrap().len();
    assert_eq!(page(offset, Some(&revision)).unwrap()["revision"], json!(revision));
    assert_eq!(page(0, Some(&revision)).unwrap(), first);

    std::fs::write(&board, "<p>other</p>\n".repeat(READ_CHUNK / 4)).unwrap();
    assert_eq!(page(offset, Some(&revision)).unwrap_err(), READ_CHANGED);
    let restarted = page(0, None).unwrap();
    assert_ne!(restarted["revision"], json!(revision));
    let next = restarted["revision"].as_str().unwrap();
    assert!(page(offset, Some(next)).is_ok());
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn design_targets_preserve_replaced_project_and_worktree_paths() {
    use std::{fs, os::unix::fs::symlink, path::Path};
    let base =
        std::env::temp_dir().join(format!("pandacode-design-target-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let project_path = base.join("project");
    let worktree_path = base.join("worktree");
    let outside = base.join("outside");
    for path in [&project_path, &worktree_path, &outside] {
        fs::create_dir(path).unwrap();
    }
    canvas::register_test_worktree(&project_path, &worktree_path);
    canvas::register_test_worktree(&project_path, &outside);
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&project_path).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let worktree = store
        .create_worktree_session_on(&task, &worktree_path, None)
        .unwrap();
    canvas::write(&outside, "secret", "outside checkout").unwrap();
    for (path, target) in [
        (project_path, Target::Project(project.id)),
        (worktree_path, Target::Task(worktree.id)),
    ] {
        assert!(canvas::list(&resolve_from(&store, &target).unwrap().1)
            .unwrap()
            .is_empty());
        fs::rename(&path, path.with_extension("original")).unwrap();
        symlink(&outside, &path).unwrap();
        assert!(resolve_from(&store, &target).is_err());
        fs::remove_file(&path).unwrap();
        fs::rename(path.with_extension("original"), &path).unwrap();
    }
    fs::remove_dir_all(base).unwrap();
}

#[cfg(unix)]
#[test]
fn round22_remote_rejects_a_replaced_checkout_parent() {
    use std::{fs, os::unix::fs::symlink, path::Path};
    let base =
        std::env::temp_dir().join(format!("pandacode-design-parent-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let parent = base.join("parent");
    let path = parent.join("project");
    fs::create_dir_all(&path).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&path).unwrap();
    let target = Target::Project(project.id);
    canvas::write(&path, "home", "fixture").unwrap();
    assert!(canvas::read(&resolve_from(&store, &target).unwrap().1, "home.html").is_ok());

    let moved = base.join("moved");
    fs::rename(&parent, &moved).unwrap();
    symlink(&moved, &parent).unwrap();
    assert!(resolve_from(&store, &target).is_err());
    fs::remove_dir_all(base).unwrap();
}

#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn phone_preview_renders_a_png_from_the_locked_snapshot() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let dir = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    canvas::write(
        &dir,
        "home",
        concat!(
            "<meta name=artboard-width content=390><meta name=artboard-height content=760>",
            "<style>body{margin:0}main{height:100vh}section{height:240px;background:blue}</style>",
            "<main></main><section></section>"
        ),
    )
    .unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&dir).unwrap();
    let store = Mutex::new(store);
    let image = preview::render(&dir, "home.html", None, preview::Options::default()).unwrap();
    let png = STANDARD.decode(image.data.as_bytes()).unwrap();
    let png = image::load_from_memory(&png).unwrap();
    assert_eq!((png.width(), png.height()), (390, 1000));
    assert_eq!(png.to_rgb8().get_pixel(20, 780).0, [0, 0, 255]);
    let pin = |x, y, revision: &str| {
        parse_add_comment(&json!({
            "projectId": project.id,
            "artboard": "home.html",
            "text": "Preview pin",
            "x": x,
            "y": y,
            "expectedCheckout": image.checkout_id,
            "expectedRenderRevision": revision,
        }))
        .unwrap()
        .save(&store, true, true)
    };
    let revision = &image.render_revision;
    let (width, height) = (f64::from(png.width()), f64::from(png.height()));
    assert!(pin(width, height, revision).is_ok());
    let section_pin = pin(20.0, 780.0, revision).unwrap();
    assert_eq!(section_pin.bbox.y, 780.0 - PIN / 2.0);
    for (x, y) in [(width + 0.01, height), (width, height + 0.01)] {
        assert_eq!(
            pin(x, y, revision).unwrap_err(),
            "Comment coordinates are outside the rendered preview."
        );
    }
    let mut forged: Vec<_> = revision.split(':').collect();
    forged[4] = "1800";
    assert!(pin(1.0, 2.0, &forged.join(":"))
        .unwrap_err()
        .contains("changed since the preview"));
    assert_eq!(canvas::comments(&dir).unwrap().len(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn parsed(name: &str, params: Value) -> Result<String> {
    super::super::parse(name, &params).expect("registered").map(|p| format!("{:?}", p.call))
}

#[test]
fn methods_have_the_right_access() {
    for (name, access, read_only) in [
        ("design.list", Access::View, true),
        ("design.read", Access::View, true),
        ("design.preview", Access::View, true),
        ("design.comments", Access::View, true),
        ("design.comment", Access::Control, false),
        ("design.resolve", Access::Control, false),
        ("design.reply", Access::Control, false),
    ] {
        let method = super::super::find(name).unwrap();
        assert_eq!((method.access, method.read_only), (access, read_only), "{name}");
    }
}

#[test]
fn targets_and_artboard_names_are_validated() {
    assert!(parsed("design.list", json!({})).unwrap_err().contains("Choose a project"));
    assert!(parsed("design.list", json!({"projectId": "p1"})).is_ok());
    assert!(parsed("design.list", json!({"projectId": "a b"})).is_err());
    let shorthand = json!({"projectId": "p1", "name": "home"});
    assert!(parsed("design.read", shorthand.clone()).is_ok());
    assert_eq!(read_name(&shorthand).unwrap(), "home");
    for bad in ["../secrets", ".hidden", "a/b", "", "x".repeat(70).as_str()] {
        assert!(parsed("design.read", json!({"projectId": "p1", "name": bad})).is_err(), "{bad}");
        assert!(parsed("design.preview", json!({"projectId": "p1", "name": bad})).is_err(), "{bad}");
    }
    assert!(parsed("design.read", json!({"projectId": "p1", "name": "home.html", "offset": -1})).is_err());
    for revision in [json!(5), json!(""), json!("r".repeat(MAX_READ_REVISION + 1))] {
        let params = json!({"projectId": "p1", "name": "home.html", "revision": revision});
        assert!(parsed("design.read", params).is_err());
    }
    let params = json!({"projectId": "p1", "name": "home.html", "offset": 7, "revision": "abc"});
    assert!(parsed("design.read", params).is_ok());
    assert!(parsed("design.comments", json!({"sessionId": "s1", "artboard": "../x"})).is_err());
    assert!(parsed("design.comments", json!({"sessionId": "s1", "artboard": null})).is_ok());
}

fn comment(id: &str, artboard: &str, status: Status, at: i64) -> Comment {
    Comment {
        status,
        created_at: at,
        id: id.into(),
        ..pin_comment(
            artboard.into(),
            0.0,
            0.0,
            "t".into(),
            0,
            ConnectAccess::Full,
        )
    }
}

#[test]
fn resolving_a_duplicate_id_updates_only_its_first_record() {
    let first = comment("a", "home.html", Status::Open, 3);
    let second = comment("a", "about.html", Status::Open, 9);
    let (next, changed, index) = with_status(&[first, second.clone()], "a", Status::Resolved, ConnectAccess::Full).unwrap();
    assert_eq!(index, 0);
    assert_eq!(changed.artboard, "home.html");
    assert_eq!(next, [changed, second]);
}

#[test]
fn comments_list_keeps_a_46_reply_discussion_and_the_older_pin() {
    let mut discussion = comment("discussion", "home.html", Status::Open, 2);
    discussion.replies = (0..46)
        .map(|index| serde_json::from_value(json!({
            "id": format!("reply-{index}"), "author": "user",
            "text": "\"".repeat(canvas::MAX_COMMENT_BYTES), "createdAt": index,
        })).unwrap())
        .collect();
    let older = comment("older", "home.html", Status::Open, 1);
    let page = listed(vec![older, discussion].into_iter().enumerate(), Some("home.html"), &Listing::default()).unwrap();
    let comments = page["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0]["id"], "discussion");
    assert_eq!(comments[1]["id"], "older");
    assert_eq!(comments[0]["replyCount"], 46);
    assert_eq!(comments[0]["repliesTruncated"], true);
    assert!(page.to_string().len() < super::super::PAGE_BUDGET);
}

#[test]
fn comments_pages_follow_sorted_anchors_and_keep_checkout_wide_indices() {
    let all = vec![
        comment("resolved", "home.html", Status::Resolved, 9),
        comment("old", "home.html", Status::Open, 1),
        comment("other", "about.html", Status::Open, 10),
        comment("new", "home.html", Status::Open, 2),
        comment("tie", "home.html", Status::Open, 2),
    ];
    let mut params = json!({"limit": 1});
    let mut indices = Vec::new();
    loop {
        let page = listed(all.clone().into_iter().enumerate(), Some("home.html"), &Listing::parse(&params).unwrap()).unwrap();
        assert_eq!(page["comments"].as_array().unwrap().len(), 1);
        indices.push(page["comments"][0]["index"].as_u64().unwrap());
        if page["hasMore"] == false {
            assert!(page["nextAfterIndex"].is_null());
            break;
        }
        params["afterIndex"] = page["nextAfterIndex"].clone();
    }
    assert_eq!(indices, [3, 4, 1, 0]);
    // A cursor on another board is not silently treated as a numeric offset.
    let page = Listing::parse(&json!({"afterIndex": 2})).unwrap();
    assert!(listed(all.into_iter().enumerate(), Some("home.html"), &page).unwrap_err().contains("Refresh comments"));
}

#[test]
fn comments_pages_preserve_salvaged_source_indices_across_gaps() {
    let dir = std::env::temp_dir().join(format!("pandacode-comment-source-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    canvas::write(&dir, "home", "<h1>Fixture</h1>").unwrap();
    let mut entries = vec![Value::Null; 500];
    entries.extend([
        json!(comment("old", "home.html", Status::Open, 1)),
        Value::Null,
        json!(comment("new", "home.html", Status::Open, 2)),
        json!(comment("resolved", "home.html", Status::Resolved, 9)),
        json!(comment("other", "about.html", Status::Open, 10)),
    ]);
    std::fs::write(dir.join(".pandacode/design/comments.json"), json!(entries).to_string()).unwrap();

    let mut params = json!({"limit": 1});
    for (id, index, has_more) in [("new", 502, true), ("old", 500, true), ("resolved", 503, false)] {
        let page = comments_on(&dir, Some("home.html"), &Listing::parse(&params).unwrap()).unwrap();
        assert_eq!(page["comments"].as_array().unwrap().len(), 1);
        assert_eq!(page["comments"][0]["id"], id);
        assert_eq!(page["comments"][0]["index"], index);
        assert_eq!(page["hasMore"], has_more);
        assert_eq!(page["nextAfterIndex"], json!(has_more.then_some(index)));
        assert_eq!(page["corrupt"], false);
        assert!(page["warning"].as_str().unwrap().contains("Skipped 501 invalid"));
        params["afterIndex"] = page["nextAfterIndex"].clone();
        params["expectedCommentsModified"] = page["commentsModified"].clone();
    }
    let thread = Listing::parse(&json!({
        "commentId": "old", "beforeReply": 0,
        "expectedCommentsModified": params["expectedCommentsModified"],
    })).unwrap();
    let page = comments_on(&dir, Some("home.html"), &thread).unwrap();
    assert_eq!(page["comments"][0]["index"], 500);
    assert_eq!(page["hasMore"], false);
    assert!(page["nextAfterIndex"].is_null());
    let missing = Listing::parse(&json!({"afterIndex": 501})).unwrap();
    assert!(comments_on(&dir, Some("home.html"), &missing).unwrap_err().contains("Refresh comments"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn comments_byte_pages_make_progress_until_every_pin_is_returned() {
    use crate::remote::{crypto, socket::MAX_FRAME};
    let all: Vec<_> = (0..100).map(|index| Comment {
        text: "\"".repeat(canvas::MAX_COMMENT_BYTES),
        ..comment(&index.to_string(), "home.html", Status::Open, index)
    }).collect();
    let mut params = json!({});
    let mut indices = Vec::new();
    let mut pages = 0;
    loop {
        let page = listed(all.clone().into_iter().enumerate(), None, &Listing::parse(&params).unwrap()).unwrap();
        let comments = page["comments"].as_array().unwrap();
        assert!(!comments.is_empty());
        assert!(page.to_string().len() < super::super::PAGE_BUDGET);
        let mut result = page.clone();
        result["checkout"] = json!("c".repeat(128));
        result["commentsModified"] = json!(u64::MAX);
        result["archived"] = json!(false);
        result["warning"] = json!("Skipped 500 invalid comment(s) in comments.json.");
        let id = "\\".repeat(200);
        let response = json!({"type": "res", "id": id, "ok": true, "result": result,
            "ts": i64::MAX, "nonce": "0".repeat(32)});
        let to = "d".repeat(200);
        let body = crypto::seal(&[0; 32], "host", &to, response.to_string().as_bytes()).unwrap();
        assert!(json!({"to": to, "ref": id, "body": body}).to_string().len() < MAX_FRAME);
        indices.extend(comments.iter().map(|comment| comment["index"].as_u64().unwrap()));
        pages += 1;
        if page["hasMore"] == false {
            break;
        }
        params["afterIndex"] = page["nextAfterIndex"].clone();
    }
    assert!(pages > 1);
    assert_eq!(indices, (0..100).rev().collect::<Vec<_>>());
}

#[test]
fn comment_reply_pages_recover_every_reply_and_fit_sealed_frames() {
    use crate::remote::{crypto, socket::MAX_FRAME};
    let mut discussion = comment("discussion", "home.html", Status::Open, 2);
    discussion.text = "\"".repeat(canvas::MAX_COMMENT_BYTES);
    discussion.note = Some("\\".repeat(canvas::MAX_COMMENT_BYTES));
    discussion.replies = (0..46).map(|index| serde_json::from_value(json!({
        "id": format!("reply-{index}"), "author": "user",
        "text": "\"".repeat(canvas::MAX_COMMENT_BYTES), "createdAt": index,
        "connectAccess": "control",
    })).unwrap()).collect();
    discussion.replies_trusted = false;
    let all = vec![discussion.clone()];
    let mut params = json!({"commentId": "discussion"});
    let mut collected = Vec::new();
    let mut pages = 0;
    loop {
        let page = listed(all.clone().into_iter().enumerate(), None, &Listing::parse(&params).unwrap()).unwrap();
        let comment = &page["comments"][0];
        assert_eq!(comment["replyCount"], 46);
        assert_eq!(comment["repliesTrusted"], false);
        let replies = comment["replies"].as_array().unwrap();
        assert!(!replies.is_empty());
        let start = comment["replyOffset"].as_u64().unwrap() as usize;
        assert_eq!(json!(replies), json!(&discussion.replies[start..start + replies.len()]));
        drop(collected.splice(0..0, replies.iter().cloned()));
        let mut result = page.clone();
        result["checkout"] = json!("c".repeat(128));
        result["commentsModified"] = json!(u64::MAX);
        result["archived"] = json!(false);
        let id = "\\".repeat(200);
        let response = json!({"type": "res", "id": id, "ok": true, "result": result,
            "ts": i64::MAX, "nonce": "0".repeat(32)});
        let to = "d".repeat(200);
        let body = crypto::seal(&[0; 32], "host", &to, response.to_string().as_bytes()).unwrap();
        assert!(json!({"to": to, "ref": id, "body": body}).to_string().len() < MAX_FRAME);
        pages += 1;
        if comment["nextBeforeReply"].is_null() {
            break;
        }
        params["beforeReply"] = comment["nextBeforeReply"].clone();
    }
    assert!(pages > 1);
    assert_eq!(json!(collected), json!(discussion.replies));
}

#[test]
fn comments_page_params_refuse_invalid_or_mixed_cursors() {
    for params in [
        json!({"afterIndex": -1}), json!({"afterIndex": 1.5}), json!({"afterIndex": "1"}),
        json!({"limit": 0}), json!({"limit": 501}), json!({"limit": 1.5}),
        json!({"beforeReply": 1}), json!({"commentId": "a", "beforeReply": 101}),
        json!({"commentId": "a", "beforeReply": -1}), json!({"commentId": "../a"}),
        json!({"commentId": "a", "afterIndex": 0}), json!({"commentId": "a", "limit": 1}),
        json!({"expectedCommentsModified": "1"}),
    ] {
        assert!(Listing::parse(&params).is_err(), "{params}");
    }
    let all = vec![comment("a", "home.html", Status::Open, 1)];
    let page = Listing::parse(&json!({"commentId": "a", "beforeReply": 1})).unwrap();
    assert!(listed(all.clone().into_iter().enumerate(), None, &page).is_err());
    let page = Listing::parse(&json!({"commentId": "missing"})).unwrap();
    assert!(listed(all.into_iter().enumerate(), None, &page).is_err());
    assert!(Listing::parse(&json!({"afterIndex": null, "beforeReply": null, "limit": null})).is_ok());
    for index in [500, 1000, usize::MAX] {
        assert!(Listing::parse(&json!({"afterIndex": index})).is_ok());
    }
}

#[test]
fn comment_pages_reject_a_changed_comments_revision() {
    let dir = std::env::temp_dir().join(format!("pandacode-comment-page-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    canvas::write(&dir, "home", "<h1>Fixture</h1>").unwrap();
    let pin = comment("a", "home.html", Status::Open, 1);
    canvas::save_comments(&dir, std::slice::from_ref(&pin)).unwrap();
    let first = comments_on(&dir, None, &Listing::default()).unwrap();
    let page = Listing::parse(&json!({"expectedCommentsModified": first["commentsModified"]})).unwrap();
    assert!(comments_on(&dir, None, &page).is_ok());
    canvas::save_comments(&dir, &[pin, comment("b", "home.html", Status::Open, 2)]).unwrap();
    assert_eq!(comments_on(&dir, None, &page).unwrap_err(),
        "Comments changed during download. Refresh comments.");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn remote_comment_and_reply_cursors_require_the_original_checkout() {
    let base = std::env::temp_dir().join(format!("pandacode-comments-{}", uuid::Uuid::new_v4()));
    let first_root = base.join("first");
    let other_root = base.join("other");
    let comments_path = |root: &Path| root.join(canvas::DIR).join("comments.json");
    for root in [&first_root, &other_root] {
        std::fs::create_dir_all(root).unwrap();
        canvas::write(root, "home", "<h1>Home</h1>").unwrap();
    }
    canvas::save_comments(&first_root, &[
        comment("a", "home.html", Status::Open, 1),
        comment("b", "home.html", Status::Open, 2),
    ]).unwrap();
    std::fs::copy(comments_path(&first_root), comments_path(&other_root)).unwrap();
    let modified = std::fs::metadata(comments_path(&first_root)).unwrap().modified().unwrap();
    std::fs::File::options().write(true).open(comments_path(&other_root)).unwrap()
        .set_modified(modified).unwrap();
    assert_eq!(
        canvas::comments_snapshot(&first_root).unwrap().modified,
        canvas::comments_snapshot(&other_root).unwrap().modified,
    );
    let first = comments_on(&first_root, None, &Listing::parse(&json!({"limit": 1})).unwrap()).unwrap();
    for mut params in [json!({"afterIndex": first["nextAfterIndex"]}), json!({"commentId": "b", "beforeReply": 0})] {
        let unguarded = Listing::parse(&params).unwrap();
        assert_eq!(comments_on(&first_root, None, &unguarded).unwrap_err(),
            "Comments changed during download. Refresh comments.");
        params["expectedCommentsModified"] = first["commentsModified"].clone();
        let page = Listing::parse(&params).unwrap();
        assert!(comments_on(&first_root, None, &page).is_ok());
        assert_eq!(comments_on(&other_root, None, &page).unwrap_err(),
            "Comments changed during download. Refresh comments.");
    }
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn remote_full_candidates_do_not_load_task_links() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let task = store.create_session(&project.id, "codex", "m", "full").unwrap();
    store.db.execute("UPDATE sessions SET draft=0 WHERE id=?1", [&task.id]).unwrap();
    store.db.execute("DROP TABLE task_links", []).unwrap();
    assert_eq!(full_access_roots(&store).unwrap(), [PathBuf::from(project.path)]);
}

#[test]
fn remote_read_admission_precedes_the_stored_route() {
    let device = uuid::Uuid::new_v4().to_string();
    let future = Instant::now() + std::time::Duration::from_secs(600);
    for _ in 0..60 {
        with_read_budget(&READ_BUDGET, &device, future, |attempt| {
            attempt.charge();
            Ok(())
        }).unwrap();
    }
    let result = budgeted_reply(
        true,
        &device,
        || panic!("rate-limited read tried to look up the target"),
        |_| panic!("rate-limited read tried to read the target"),
    );
    assert_eq!(result.unwrap_err(), "Reading designs too quickly from this device. Try again in 1 s.");
}

#[test]
fn view_reads_share_a_per_device_budget_with_refill_and_lock_refunds() {
    use std::time::{Duration, Instant};
    let budget = Mutex::new(ReadBudget::default());
    let start = Instant::now();
    for _ in 0..120 {
        let failure = with_read_budget(&budget, "phone-a", start, |_| -> Result<()> {
            Err("refused before checkout lock".into())
        });
        assert_eq!(failure.unwrap_err(), "refused before checkout lock");
    }
    for index in 0..60 {
        // All three read methods use this same bucket, including failed reads under lock.
        let result = with_read_budget(&budget, "phone-a", start, |attempt| {
            attempt.lock_taken();
            if index % 3 == 0 { Err("missing board".into()) } else { Ok(()) }
        });
        assert_eq!(result.is_err(), index % 3 == 0);
    }
    let limited = || with_read_budget(&budget, "phone-a", start, |_| Ok(()));
    assert_eq!(limited().unwrap_err(), "Reading designs too quickly from this device. Try again in 1 s.");
    with_read_budget(&budget, "phone-b", start, |_| Ok(())).unwrap();
    with_read_budget(&budget, "phone-a", start + Duration::from_secs(1), |_| Ok(())).unwrap();
    assert!(with_read_budget(&budget, "phone-a", start + Duration::from_secs(1), |_| Ok(())).is_err());
    for _ in 0..60 {
        with_read_budget(&budget, "phone-a", start + Duration::from_secs(61), |_| Ok(())).unwrap();
    }
}
