//! `pandacode_design_generate` (Bambooed): offered only while connected, and saved through
//! `pandacode_design_write`'s own path.
use super::*;
use crate::bambooed::{design_summary, DesignRequest, DESIGN_TOOL};
use crate::design::tools::{approval_names, catalog_for_with, listed};

fn names(tools: Vec<Value>) -> Vec<String> {
    tools.iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn generate_is_listed_only_with_write_tools_while_connected() {
    assert!(!names(catalog_for_with(DesignTools::Full, false)).contains(&DESIGN_TOOL.to_owned()));
    assert!(names(catalog_for_with(DesignTools::Full, true)).contains(&DESIGN_TOOL.to_owned()));
    for read_only in [DesignTools::ReadOnly, DesignTools::ReadOnlyWithoutScreenshots] {
        assert!(!names(catalog_for_with(read_only, true)).contains(&DESIGN_TOOL.to_owned()));
    }
    assert!(!names(catalog()).contains(&DESIGN_TOOL.to_owned()));
    assert!(requires_approval(DESIGN_TOOL, &json!({})));
    assert!(MUTATING_TOOLS.contains(&DESIGN_TOOL));
    assert!(crate::worker_approvals::is_bare_design_tool_name(DESIGN_TOOL));
}

/// 0.3.179 named `pandacode_design_generate` for approval even when signed out, where it is not
/// listed, and the host refused every agent with "Invalid host tool approval catalog".
#[test]
fn approvals_name_only_listed_design_tools() {
    for tools in [DesignTools::Full, DesignTools::ReadOnly, DesignTools::ReadOnlyWithoutScreenshots] {
        for connected in [false, true] {
            let own = listed(catalog_for_with(tools, connected));
            let approvals = approval_names(&own);
            let generate = approvals.contains(&DESIGN_TOOL.to_owned());
            assert_eq!(generate, connected && tools == DesignTools::Full, "{tools:?} {connected}");
            assert_eq!(approvals.is_empty(), tools != DesignTools::Full, "{tools:?} {connected}");
            let host = crate::providers::ToolHost {
                tools: own,
                approval_tools: approvals.into_iter().collect(),
                handler: std::sync::Arc::new(|_, args| Box::pin(async move { Ok(args) })),
            };
            crate::providers::validate_tool_host(host).unwrap();
        }
    }
}

#[tokio::test]
async fn a_generated_page_is_saved_like_design_write() {
    let reply = json!({"choices":[{"message":{"content":"```html\n<!doctype html><html><head><title>P</title></head><body><h1>Pricing</h1></body></html>\n```","reasoning_content":"thinking"}}]});
    let mock = crate::bambooed::tests::Mock::start(200, reply).await;
    let request = DesignRequest::parse(&json!({"name":"pricing","brief":"A pricing page","width":390})).unwrap();
    let html = request.generate_at(&mock.base, "bk_test").await.unwrap();
    let args = request.write_args(&html);
    validate("pandacode_design_write", &args).unwrap();
    let t = checkout();
    let saved = tool(&t.0, "pandacode_design_write", &args).unwrap();
    let summary = design_summary(&saved);
    assert_eq!(summary["saved"], "pricing.html");
    assert_eq!(summary["bytes"], html.len() as u64);
    assert!(summary["modified"].is_u64());
    assert!(!summary.to_string().contains("<h1>"));
    let stored = read(&t.0, "pricing").unwrap();
    assert!(stored.contains("<meta name=\"artboard-width\" content=\"390\">") && stored.contains("<h1>Pricing</h1>"));
    assert_eq!(canvas_read(&t.0).unwrap().boards["pricing.html"].width, Some(390.0));
    // Same conflict rule as design_write: an existing board is never replaced blind.
    assert!(tool(&t.0, "pandacode_design_write", &args).is_err());
    // An invalid name or width is refused before any generation.
    assert!(validate("pandacode_design_write", &DesignRequest::parse(&json!({"name":"../x","brief":"b"})).unwrap().write_args("")).is_err());
    assert!(validate("pandacode_design_write", &DesignRequest::parse(&json!({"name":"x","brief":"b","width":10})).unwrap().write_args("")).is_err());
}
