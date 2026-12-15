//! SQLite from the project tree: the connection, its console, a script and its rows.

use gpui::TestAppContext;

use super::{click, keys, open_file, open_project, project, right_click, settle, wait_until};

#[gpui::test]
fn a_script_in_the_console_writes_the_database_and_shows_rows(cx: &mut TestAppContext) {
    // An empty .db file is a new SQLite database.
    let root = project(&[("shop.db", "")]);
    let db = root.join("shop.db");
    let (ws, cx) = open_project(cx, root);

    // Opening it from the tree adds the connection to the Database panel.
    open_file(&ws, cx, &db);
    right_click(cx, "db-row-shop.db");
    click(cx, "db-console");
    let console = ws.read_with(cx, |ws, cx| ws.active_db_console(cx)).expect("the console tab");

    cx.simulate_input("create table items(id integer primary key, name text);\n");
    cx.simulate_input("insert into items(name) values ('apple'), ('pear');\n");
    cx.simulate_input("select name from items order by id;");
    cx.simulate_keystrokes(&keys("mod-a"));
    cx.simulate_keystrokes(&keys("mod-enter"));
    wait_until(cx, "the script to finish", |cx| console.read_with(cx, |c, cx| c.finished(cx)).is_some());

    let (rows, status) = console.read_with(cx, |c, cx| c.finished(cx)).unwrap();
    assert_eq!(rows, vec![vec!["apple".to_string()], vec!["pear".to_string()]], "status: {status}");
    let header = std::fs::read(&db).unwrap();
    assert!(header.starts_with(b"SQLite format 3\0"), "written to shop.db");
    settle(cx);
}
