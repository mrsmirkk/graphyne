//! The ☰ menu.

use gpui::TestAppContext;

use super::{click, open_project, project};

#[gpui::test]
fn report_a_problem_opens_a_filled_in_bug_report(cx: &mut TestAppContext) {
    let root = project(&[("a.txt", "a\n")]);
    let (_ws, cx) = open_project(cx, root);

    click(cx, "file-menu");
    click(cx, "file-report");
    let url = cx.opened_url().expect("a page opened in the browser");
    assert!(url.starts_with("https://github.com/mrsmirkk/graphyne/issues/new?template=bug_report.yml"), "{url}");
    let version = graphyne_core::update::current_version();
    assert!(url.contains(&format!("version={version}")), "{url}");
    assert!(url.contains("&system="), "{url}");
}
