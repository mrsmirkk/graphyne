//! An open connection on a thread of its own. Requests are queued there and answered on
//! channels (await them with `recv_async`), so the UI never waits on the database. A
//! connection that was lost is opened again, with its SSH tunnel, before the next request.

use crate::config::{DbConfig, DbKind};
use crate::{Driver, Interrupter, QueryOutcome, ResultSet, RowCount, Schema, StatementResult, split};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce(&mut dyn Driver) + Send>;

/// After a pause this long, a request first checks that the connection still answers.
const PAUSE: Duration = Duration::from_secs(30);

/// Added to the error of a request that found the connection gone.
const RECONNECTS: &str = "The connection to the server was lost; the next run connects again.";

pub struct DbSession {
    jobs: flume::Sender<Job>,
    /// The stop button of the connection open now (a new one after connecting again).
    interrupt: Arc<Mutex<Interrupter>>,
}

/// An open connection, and the SSH tunnel it goes through.
struct Opened {
    driver: Box<dyn Driver>,
    interrupt: Interrupter,
    tunnel: Option<crate::ssh::Tunnel>,
}

impl DbSession {
    /// Connect (blocking until the connection is open or has failed), with the password
    /// saved for it. The thread ends when the session is dropped.
    pub fn open(config: &DbConfig) -> Result<DbSession, String> {
        let saved = |key: Option<&str>| -> Result<Option<String>, String> {
            match key {
                Some(key) => crate::secrets::get_password(key),
                None => Ok(None),
            }
        };
        let server = config.kind.server();
        let password = saved(server.and_then(|s| s.secret.as_deref()))?;
        let ssh_secret = saved(server.and_then(|s| s.ssh.as_ref()).and_then(|t| t.secret.as_deref()))?;
        Self::open_with(config, password, ssh_secret)
    }

    /// Connect with this `password` and SSH password / passphrase (the connection form's Test,
    /// before anything is saved).
    pub fn open_with(config: &DbConfig, password: Option<String>, ssh_secret: Option<String>) -> Result<DbSession, String> {
        let kind = config.kind.clone();
        Self::spawn(&config.name, PAUSE, move || connect(&kind, password.clone(), ssh_secret.as_deref()))
    }

    /// The session's thread around `connect`. Blocks until the first connection is open or
    /// has failed; the thread ends when the session is dropped.
    fn spawn(name: &str, pause: Duration, connect: impl FnMut() -> Result<Opened, String> + Send + 'static) -> Result<DbSession, String> {
        let (jobs, queue) = flume::unbounded::<Job>();
        let (ready_tx, ready) = flume::bounded(1);
        let interrupt: Arc<Mutex<Interrupter>> = Arc::new(Mutex::new(Arc::new(|| {})));
        let stop = interrupt.clone();
        std::thread::Builder::new()
            .name(format!("db: {name}"))
            .spawn(move || serve(queue, connect, pause, stop, ready_tx))
            .map_err(|e| e.to_string())?;
        ready.recv().map_err(|_| "the connection thread stopped".to_string())??;
        Ok(DbSession { jobs, interrupt })
    }

    fn call<T: Send + 'static>(&self, f: impl FnOnce(&mut dyn Driver) -> T + Send + 'static) -> flume::Receiver<T> {
        let (tx, rx) = flume::bounded(1);
        // If the thread is gone, `rx` reports a disconnect to the waiting side.
        let _ = self.jobs.send(Box::new(move |driver: &mut dyn Driver| drop(tx.send(f(driver)))));
        rx
    }

    pub fn schema(&self) -> flume::Receiver<Result<Schema, String>> {
        self.call(|d| d.schema())
    }

    /// Run a script statement by statement, stopping at the first error.
    pub fn run_script(&self, sql: String, limit: usize) -> flume::Receiver<Vec<QueryOutcome>> {
        self.call(move |d| {
            let mut out = Vec::new();
            for range in split::statements(&sql) {
                let statement = sql[range].to_string();
                let started = Instant::now();
                let result = d.run(&statement, limit);
                let failed = result.is_err();
                out.push(QueryOutcome { sql: statement, result, elapsed: started.elapsed() });
                if failed {
                    break;
                }
            }
            out
        })
    }

    /// The server's name and version ("PostgreSQL 17.10").
    pub fn version(&self) -> flume::Receiver<Result<String, String>> {
        self.call(|d| d.version())
    }

    /// A table's rows (at most `limit`) and how many it has in total.
    pub fn table_rows(&self, schema: Option<String>, table: String, limit: usize) -> flume::Receiver<(Result<ResultSet, String>, Option<RowCount>)> {
        self.call(move |d| {
            // LIMIT keeps a huge table from being read to the end.
            let sql = format!("SELECT * FROM {} LIMIT {}", d.quote_table(schema.as_deref(), &table), limit + 1);
            let rows = d.run(&sql, limit).map(|r| match r {
                StatementResult::Rows(rows) => rows,
                StatementResult::Done { .. } => ResultSet::default(),
            });
            let total = d.count_rows(schema.as_deref(), &table).ok();
            (rows, total)
        })
    }

    /// Save grid edits: all statements in one transaction, or none of them. `Ok(rows
    /// changed)`, or the failing statement's index and the error (everything rolled back).
    pub fn run_transaction(&self, begin: &'static str, statements: Vec<crate::EditStatement>) -> flume::Receiver<Result<u64, (usize, String)>> {
        self.call(move |d| {
            d.run(begin, 0).map_err(|e| (0, e))?;
            let mut total = 0;
            for (i, statement) in statements.iter().enumerate() {
                let failed = match d.run(&statement.sql, 0) {
                    Ok(StatementResult::Done { affected: 0 }) if statement.expect_one_row => {
                        Some("the row was not found: it may have been changed or deleted elsewhere. Reload and try again.".to_string())
                    }
                    Ok(StatementResult::Done { affected }) => {
                        total += affected;
                        None
                    }
                    Ok(StatementResult::Rows(_)) => None,
                    Err(e) => Some(e),
                };
                if let Some(e) = failed {
                    let _ = d.run("ROLLBACK", 0);
                    return Err((i, e));
                }
            }
            d.run("COMMIT", 0).map_err(|e| (statements.len(), e))?;
            Ok(total)
        })
    }

    /// Stop the statement that is running now; it ends with an "interrupted" error.
    pub fn interrupt(&self) {
        let stop = self.interrupt.lock().unwrap_or_else(|e| e.into_inner()).clone();
        stop()
    }
}

/// Open `kind`'s connection, through a new SSH tunnel when it has one.
fn connect(kind: &DbKind, password: Option<String>, ssh_secret: Option<&str>) -> Result<Opened, String> {
    let server = match kind {
        DbKind::Sqlite { path } => {
            let (driver, interrupt) = crate::sqlite::open(path)?;
            return Ok(Opened { driver: Box::new(driver), interrupt, tunnel: None });
        }
        DbKind::Postgres(server) | DbKind::Mysql(server) => server,
    };
    // Through SSH: the driver connects to the tunnel's local end.
    let tunnel = match &server.ssh {
        Some(ssh) => Some(crate::ssh::open(ssh, &server.host, server.port, ssh_secret)?),
        None => None,
    };
    let local = match &tunnel {
        Some(t) => crate::ServerConfig { ssh: None, via: Some(std::net::SocketAddr::from(([127, 0, 0, 1], t.port))), ..server.clone() },
        None => server.clone(),
    };
    // The driver only sees the tunnel close; ssh knows why.
    let why = |e: String| match &tunnel {
        Some(t) => t.explain(e),
        None => e,
    };
    let (driver, interrupt): (Box<dyn Driver>, Interrupter) = match kind {
        DbKind::Mysql(_) => crate::mysql_driver::open(&local, password).map(|(d, i)| (Box::new(d) as Box<dyn Driver>, i)).map_err(why)?,
        _ => crate::pg::open(&local, password).map(|(d, i)| (Box::new(d) as Box<dyn Driver>, i)).map_err(why)?,
    };
    Ok(Opened { driver, interrupt, tunnel })
}

/// Run the requests one by one. Before one, the connection is opened again when the last
/// request found it gone, when its SSH tunnel has ended (the network dropped, the computer
/// slept) or when it doesn't answer after a pause (the server closed it while idle).
fn serve(
    queue: flume::Receiver<Job>,
    mut connect: impl FnMut() -> Result<Opened, String>,
    pause: Duration,
    stop: Arc<Mutex<Interrupter>>,
    ready: flume::Sender<Result<(), String>>,
) {
    let set_stop = |o: &Opened| *stop.lock().unwrap_or_else(|e| e.into_inner()) = o.interrupt.clone();
    let mut current = match connect() {
        Ok(o) => {
            set_stop(&o);
            let _ = ready.send(Ok(()));
            Ok(o)
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut lost = false;
    let mut used = Instant::now();
    while let Ok(job) = queue.recv() {
        let stale = match &mut current {
            Ok(o) => lost || o.tunnel.as_mut().is_some_and(|t| t.ended()) || (used.elapsed() >= pause && !o.driver.alive()),
            Err(_) => true,
        };
        if stale {
            // The old connection and its ssh go first.
            drop(std::mem::replace(&mut current, Err(String::new())));
            current = connect();
            if let Ok(o) = &current {
                set_stop(o);
            }
        }
        match &mut current {
            Ok(o) => {
                let mut watched = Watch { driver: o.driver.as_mut(), lost: false };
                job(&mut watched);
                lost = watched.lost;
            }
            Err(e) => job(&mut Gone(format!("Could not connect again: {e}"))),
        }
        used = Instant::now();
    }
}

/// The connection's driver, noticing when a request finds the connection gone (and saying
/// so in its error).
struct Watch<'a> {
    driver: &'a mut dyn Driver,
    lost: bool,
}

impl Watch<'_> {
    fn check<T>(&mut self, result: Result<T, String>) -> Result<T, String> {
        result.map_err(|e| {
            self.lost = self.lost || self.driver.lost();
            if self.lost { format!("{e}\n{RECONNECTS}") } else { e }
        })
    }
}

impl Driver for Watch<'_> {
    fn schema(&mut self) -> Result<Schema, String> {
        let r = self.driver.schema();
        self.check(r)
    }
    fn run(&mut self, sql: &str, limit: usize) -> Result<StatementResult, String> {
        let r = self.driver.run(sql, limit);
        self.check(r)
    }
    fn count_rows(&mut self, schema: Option<&str>, table: &str) -> Result<RowCount, String> {
        let r = self.driver.count_rows(schema, table);
        self.check(r)
    }
    fn quote_ident(&self, name: &str) -> String {
        self.driver.quote_ident(name)
    }
    fn quote_table(&self, schema: Option<&str>, table: &str) -> String {
        self.driver.quote_table(schema, table)
    }
    fn version(&mut self) -> Result<String, String> {
        let r = self.driver.version();
        self.check(r)
    }
}

/// No connection (opening it again failed): every request says why, and the next one tries
/// again.
struct Gone(String);

impl Driver for Gone {
    fn schema(&mut self) -> Result<Schema, String> {
        Err(self.0.clone())
    }
    fn run(&mut self, _: &str, _: usize) -> Result<StatementResult, String> {
        Err(self.0.clone())
    }
    fn count_rows(&mut self, _: Option<&str>, _: &str) -> Result<RowCount, String> {
        Err(self.0.clone())
    }
    fn quote_ident(&self, name: &str) -> String {
        name.to_string()
    }
    fn version(&mut self) -> Result<String, String> {
        Err(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DbKind, Value};

    /// A server for the integration tests from `var` = `host:port:user:password`; they are
    /// skipped when it is not set (no servers on a normal build machine).
    fn server(var: &str, mysql: bool) -> Option<(DbConfig, String)> {
        let spec = std::env::var(var).ok()?;
        let mut parts = spec.splitn(4, ':');
        let (host, port, user, password) = (parts.next()?, parts.next()?.parse().ok()?, parts.next()?, parts.next().unwrap_or(""));
        let server = crate::ServerConfig { host: host.into(), port, user: user.into(), ..Default::default() };
        let kind = if mysql { DbKind::Mysql(server) } else { DbKind::Postgres(server) };
        Some((DbConfig::server("test", kind, &[]), password.to_string()))
    }

    /// Through an SSH tunnel: `GRAPHYNE_TEST_SSH` = `host:port:key file` (a key without a
    /// passphrase: the test binary can't answer ssh's prompt), with `GRAPHYNE_TEST_PG` /
    /// `GRAPHYNE_TEST_MYSQL` as the SSH host sees the database.
    #[test]
    fn through_ssh() {
        let Ok(spec) = std::env::var("GRAPHYNE_TEST_SSH") else { return };
        let mut parts = spec.splitn(3, ':');
        let (Some(host), Some(Ok(port)), Some(key)) = (parts.next(), parts.next().map(str::parse), parts.next()) else { panic!("GRAPHYNE_TEST_SSH = host:port:key") };
        let tunnel = crate::SshConfig { host: host.into(), port, key_file: Some(key.into()), ..Default::default() };
        for (var, mysql) in [("GRAPHYNE_TEST_PG", false), ("GRAPHYNE_TEST_MYSQL", true)] {
            let Some((mut config, password)) = server(var, mysql) else { continue };
            if let DbKind::Postgres(s) | DbKind::Mysql(s) = &mut config.kind {
                s.ssh = Some(tunnel.clone());
            }
            let db = DbSession::open_with(&config, Some(password), None).unwrap();
            let version = db.version().recv().unwrap().unwrap();
            assert!(version.starts_with("PostgreSQL ") || version.starts_with("MariaDB ") || version.starts_with("MySQL "), "{version}");
            let outcomes = db.run_script("SELECT 41 + 1".into(), 10).recv().unwrap();
            assert_eq!(rows(&outcomes[0]).rows[0][0].to_text(), "42");
            comes_back(&db, mysql);
        }
    }

    /// The server ends the session's connection: a request after that may report it, and
    /// the one after runs on a new connection.
    fn comes_back(db: &DbSession, mysql: bool) {
        let kill = if mysql {
            let id = db.run_script("SELECT CONNECTION_ID()".into(), 1).recv().unwrap();
            format!("KILL {}", rows(&id[0]).rows[0][0].to_text())
        } else {
            "SELECT pg_terminate_backend(pg_backend_pid())".to_string()
        };
        let _ = db.run_script(kill, 1).recv().unwrap();
        let first = db.run_script("SELECT 41 + 1".into(), 10).recv().unwrap();
        if let Err(e) = &first[0].result {
            assert!(e.ends_with(RECONNECTS), "{e}");
        }
        let again = db.run_script("SELECT 41 + 1".into(), 10).recv().unwrap();
        assert_eq!(rows(&again[0]).rows[0][0].to_text(), "42");
    }

    /// A driver answering "Fake N"; `drop` (or its flag) ends its connection.
    struct Fake {
        n: usize,
        gone: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Driver for Fake {
        fn schema(&mut self) -> Result<Schema, String> {
            Ok(Schema::default())
        }
        fn run(&mut self, sql: &str, _: usize) -> Result<StatementResult, String> {
            if sql == "drop" {
                self.gone.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if self.lost() { Err("connection reset".into()) } else { Ok(StatementResult::Done { affected: 0 }) }
        }
        fn count_rows(&mut self, _: Option<&str>, _: &str) -> Result<RowCount, String> {
            Err("no count".into())
        }
        fn quote_ident(&self, name: &str) -> String {
            name.into()
        }
        fn version(&mut self) -> Result<String, String> {
            if self.lost() { Err("connection reset".into()) } else { Ok(format!("Fake {}", self.n)) }
        }
        fn lost(&mut self) -> bool {
            self.gone.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn alive(&mut self) -> bool {
            !self.lost()
        }
    }

    /// Sessions over Fake drivers: the flags of the connections opened so far, and a switch
    /// that makes connecting fail.
    fn fake_session(pause: Duration) -> (DbSession, Arc<Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>>, Arc<std::sync::atomic::AtomicBool>) {
        let flags: Arc<Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>>> = Arc::default();
        let refuse = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (f, r) = (flags.clone(), refuse.clone());
        let connect = move || {
            if r.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("server down".to_string());
            }
            let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let mut list = f.lock().unwrap();
            list.push(gone.clone());
            Ok(Opened { driver: Box::new(Fake { n: list.len(), gone }), interrupt: Arc::new(|| {}), tunnel: None })
        };
        (DbSession::spawn("fake", pause, connect).unwrap(), flags, refuse)
    }

    #[test]
    fn a_lost_connection_is_opened_again() {
        let (db, _, refuse) = fake_session(Duration::from_secs(3600));
        assert_eq!(db.version().recv().unwrap().unwrap(), "Fake 1");
        // The request that finds the connection gone says so; the next one has a new connection.
        let out = db.run_script("drop".into(), 10).recv().unwrap();
        assert_eq!(out[0].result.as_ref().unwrap_err(), &format!("connection reset\n{RECONNECTS}"));
        assert_eq!(db.version().recv().unwrap().unwrap(), "Fake 2");
        // While the server can't be reached, requests say why; once it can, they work again.
        db.run_script("drop".into(), 10).recv().unwrap();
        refuse.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(db.version().recv().unwrap().unwrap_err(), "Could not connect again: server down");
        assert_eq!(db.run_script("SELECT 1".into(), 10).recv().unwrap()[0].result.as_ref().unwrap_err(), "Could not connect again: server down");
        refuse.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(db.version().recv().unwrap().unwrap(), "Fake 3");
    }

    #[test]
    fn an_idle_connection_is_checked_first() {
        // Closed by the server while idle: after the pause, the request quietly gets a new one.
        let (db, flags, _) = fake_session(Duration::ZERO);
        assert_eq!(db.version().recv().unwrap().unwrap(), "Fake 1");
        flags.lock().unwrap()[0].store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(db.version().recv().unwrap().unwrap(), "Fake 2");
        // A live one is kept.
        assert_eq!(db.version().recv().unwrap().unwrap(), "Fake 2");
    }

    fn rows(outcome: &QueryOutcome) -> &ResultSet {
        match &outcome.result {
            Ok(StatementResult::Rows(r)) => r,
            other => panic!("{}: {other:?}", outcome.sql),
        }
    }

    #[test]
    fn postgres_server() {
        let Some((config, password)) = server("GRAPHYNE_TEST_PG", false) else { return };
        let db = DbSession::open_with(&config, Some(password), None).unwrap();
        assert!(db.version().recv().unwrap().unwrap().starts_with("PostgreSQL "));
        let script = "DROP SCHEMA IF EXISTS graphyne_test CASCADE;
            CREATE SCHEMA graphyne_test;
            CREATE TABLE graphyne_test.items (id int PRIMARY KEY, price numeric(10,2), made date, at timestamp, tags text[], meta jsonb, uid uuid, ok boolean, wait interval, ip inet, raw bytea);
            INSERT INTO graphyne_test.items VALUES (1, 12.50, '2026-11-21', '2026-11-21 10:20:30.5', '{a,\"b c\"}', '{\"k\": [1, 2]}', '12345678-9abc-def0-0102-030405060708', true, '1 day 02:00:00', '10.1.2.3', '\\xcafe'), (2, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
            CREATE FUNCTION graphyne_test.twice(x int) RETURNS int AS $$ BEGIN RETURN x * 2; END; $$ LANGUAGE plpgsql;
            SELECT *, graphyne_test.twice(id) AS twice FROM graphyne_test.items ORDER BY id;";
        let out = db.run_script(script.into(), 100).recv().unwrap();
        let result = rows(out.last().unwrap());
        assert_eq!(result.columns.last().map(String::as_str), Some("twice"));
        let first: Vec<String> = result.rows[0].iter().map(Value::to_text).collect();
        assert_eq!(
            first,
            ["1", "12.50", "2026-11-21", "2026-11-21 10:20:30.5", "{a,\"b c\"}", "{\"k\": [1, 2]}", "12345678-9abc-def0-0102-030405060708", "true", "1 day 02:00:00", "10.1.2.3", "0xCAFE (2 bytes)", "2"]
        );
        assert!(result.rows[1][1..11].iter().all(Value::is_null));
        assert_eq!(result.rows[0][1], Value::Num("12.50".into()));

        let schema = db.schema().recv().unwrap().unwrap();
        let items = schema.tables.iter().find(|t| t.name == "items").expect("items listed");
        assert_eq!(items.schema.as_deref(), Some("graphyne_test"));
        assert!(items.columns[0].primary_key && items.columns[4].type_name == "text[]");
        let (page, total) = db.table_rows(Some("graphyne_test".into()), "items".into(), 1).recv().unwrap();
        assert!(page.unwrap().truncated);
        assert_eq!(total, Some(RowCount { rows: 2, exact: true }));

        let err = db.run_script("SELECT * FROM graphyne_test.missing".into(), 10).recv().unwrap();
        assert!(err[0].result.as_ref().unwrap_err().contains("does not exist"), "{:?}", err[0].result);
        let running = db.run_script("SELECT pg_sleep(30)".into(), 10);
        std::thread::sleep(std::time::Duration::from_millis(300));
        db.interrupt();
        let stopped = running.recv_timeout(std::time::Duration::from_secs(10)).expect("pg_sleep was cancelled");
        assert!(stopped[0].result.as_ref().unwrap_err().contains("cancel"), "{:?}", stopped[0].result);
        db.run_script("DROP SCHEMA graphyne_test CASCADE".into(), 10).recv().unwrap();
    }

    #[test]
    fn mysql_server() {
        let Some((config, password)) = server("GRAPHYNE_TEST_MYSQL", true) else { return };
        let db = DbSession::open_with(&config, Some(password), None).unwrap();
        let version = db.version().recv().unwrap().unwrap();
        assert!(version.starts_with("MariaDB ") || version.starts_with("MySQL "), "{version}");
        let script = "DROP DATABASE IF EXISTS graphyne_test;
            CREATE DATABASE graphyne_test;
            CREATE TABLE graphyne_test.items (id INT PRIMARY KEY, price DECIMAL(10,2), big BIGINT UNSIGNED, raw VARBINARY(4), at DATETIME, note TEXT, f DOUBLE);
            INSERT INTO graphyne_test.items VALUES (1, 12.50, 18446744073709551615, x'CAFE', '2026-11-21 10:20:30', 'a;b', 0.25), (2, NULL, NULL, NULL, NULL, NULL, NULL);
            SELECT * FROM graphyne_test.items ORDER BY id;";
        let out = db.run_script(script.into(), 100).recv().unwrap();
        assert_eq!(out[3].result, Ok(StatementResult::Done { affected: 2 }));
        let result = rows(out.last().unwrap());
        assert_eq!(
            result.rows[0],
            vec![Value::Int(1), Value::Num("12.50".into()), Value::Num("18446744073709551615".into()), Value::blob(&[0xCA, 0xFE]), Value::Text("2026-11-21 10:20:30".into()), Value::Text("a;b".into()), Value::Real(0.25)]
        );
        assert!(result.rows[1][1..].iter().all(Value::is_null));

        // Without a database in the connection, tables come with their database.
        let schema = db.schema().recv().unwrap().unwrap();
        let items = schema.tables.iter().find(|t| t.name == "items" && t.schema.as_deref() == Some("graphyne_test")).expect("items listed");
        assert!(items.columns[0].primary_key && items.columns[1].type_name == "decimal(10,2)");
        let (page, total) = db.table_rows(Some("graphyne_test".into()), "items".into(), 1).recv().unwrap();
        assert!(page.unwrap().truncated);
        assert_eq!(total, Some(RowCount { rows: 2, exact: true }));

        let err = db.run_script("SELECT * FROM graphyne_test.missing".into(), 10).recv().unwrap();
        assert!(err[0].result.as_ref().unwrap_err().contains("doesn't exist"), "{:?}", err[0].result);
        let running = db.run_script("SELECT COUNT(*) FROM information_schema.COLUMNS a, information_schema.COLUMNS b, information_schema.COLUMNS c".into(), 10);
        std::thread::sleep(std::time::Duration::from_millis(300));
        db.interrupt();
        let stopped = running.recv_timeout(std::time::Duration::from_secs(10)).expect("the query was killed");
        assert!(stopped[0].result.as_ref().unwrap_err().contains("interrupted"), "{:?}", stopped[0].result);
        db.run_script("DROP DATABASE graphyne_test".into(), 10).recv().unwrap();
    }

    fn temp_db(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("graphyne-db-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.sqlite");
        let _ = std::fs::remove_file(&path);
        crate::create_sqlite(&path).unwrap();
        path
    }

    #[test]
    fn scripts_schema_and_tables() {
        let path = temp_db("script");
        assert!(crate::is_sqlite_file(&path));
        let db = DbSession::open(&DbConfig::sqlite(&path, &[])).unwrap();
        let script = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, score REAL, avatar BLOB);
            INSERT INTO users (name, score, avatar) VALUES ('Ann', 9.5, x'CAFE'), ('Bob', NULL, NULL);
            CREATE VIEW good AS SELECT name FROM users WHERE score > 5;
            SELECT id, name, score, avatar FROM users ORDER BY id;"
            .to_string();
        let out = db.run_script(script, 100).recv().unwrap();
        assert_eq!(out.len(), 4);
        assert_eq!(out[1].result, Ok(StatementResult::Done { affected: 2 }));
        let Ok(StatementResult::Rows(rows)) = &out[3].result else { panic!("{:?}", out[3].result) };
        assert_eq!(rows.columns, ["id", "name", "score", "avatar"]);
        assert_eq!(rows.rows[0], vec![Value::Int(1), Value::Text("Ann".into()), Value::Real(9.5), Value::blob(&[0xCA, 0xFE])]);
        assert!(rows.rows[1][2].is_null());

        let schema = db.schema().recv().unwrap().unwrap();
        assert_eq!(schema.tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["users"]);
        assert_eq!(schema.views[0].name, "good");
        let id = &schema.tables[0].columns[0];
        assert!(id.primary_key && id.type_name == "INTEGER");
        assert!(schema.tables[0].columns[1].not_null);

        // An error stops the script; earlier statements stay done.
        let out = db.run_script("INSERT INTO users (name) VALUES ('Cy'); SELEC 1; DELETE FROM users;".into(), 100).recv().unwrap();
        assert_eq!(out.len(), 2);
        assert!(out[1].result.as_ref().unwrap_err().contains("syntax error"));

        let (rows, total) = db.table_rows(None, "users".into(), 2).recv().unwrap();
        let rows = rows.unwrap();
        assert_eq!((rows.rows.len(), rows.truncated, total), (2, true, Some(RowCount { rows: 3, exact: true })));
        assert!(db.version().recv().unwrap().unwrap().starts_with("SQLite 3."));
        drop(db);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn grid_edits_save_all_or_nothing() {
        use crate::CellEdit;
        let path = temp_db("edits");
        let config = DbConfig::sqlite(&path, &[]);
        let kind = config.kind.clone();
        let db = DbSession::open(&config).unwrap();
        db.run_script("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, n INTEGER DEFAULT 5); INSERT INTO t VALUES (1, 'a', 1), (2, 'b', 2), (3, 'c', 3);".into(), 10).recv().unwrap();
        let table = kind.quote_table(None, "t");
        let (one, two, missing) = (Value::Int(1), Value::Int(2), Value::Int(99));
        let statements = vec![
            kind.delete_sql(&table, &[("id", &two)]),
            kind.update_sql(&table, &[("name", &CellEdit::Text("it's".into())), ("n", &CellEdit::Null)], &[("id", &one)]),
            kind.insert_sql(&table, &[("name", &CellEdit::Text("new".into()))]),
        ];
        assert_eq!(db.run_transaction(kind.begin_sql(), statements).recv().unwrap(), Ok(3));
        let rows = |db: &DbSession| match db.run_script("SELECT id, name, n FROM t ORDER BY id".into(), 10).recv().unwrap().remove(0).result {
            Ok(StatementResult::Rows(r)) => r.rows,
            other => panic!("{other:?}"),
        };
        let after = rows(&db);
        assert_eq!(after.len(), 3);
        assert_eq!(after[0], vec![Value::Int(1), Value::Text("it's".into()), Value::Null]);
        assert_eq!(after[2], vec![Value::Int(4), Value::Text("new".into()), Value::Int(5)]);

        // A row changed elsewhere: nothing is saved, not even the statements before it.
        let statements = vec![kind.delete_sql(&table, &[("id", &one)]), kind.update_sql(&table, &[("name", &CellEdit::Text("x".into()))], &[("id", &missing)])];
        let (index, error) = db.run_transaction(kind.begin_sql(), statements).recv().unwrap().unwrap_err();
        assert_eq!(index, 1);
        assert!(error.contains("not found"), "{error}");
        assert_eq!(rows(&db), after);
        drop(db);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn missing_files_are_not_created_and_queries_can_be_stopped() {
        let missing = std::env::temp_dir().join("graphyne-db-surely-missing.sqlite");
        let Err(error) = DbSession::open(&DbConfig::sqlite(&missing, &[])) else { panic!("opened a missing file") };
        assert!(error.contains("not found"), "{error}");
        assert!(!missing.exists());

        let path = temp_db("interrupt");
        let db = DbSession::open(&DbConfig::sqlite(&path, &[])).unwrap();
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n".to_string();
        let running = db.run_script(endless, 10);
        std::thread::sleep(std::time::Duration::from_millis(200));
        db.interrupt();
        let out = running.recv_timeout(std::time::Duration::from_secs(10)).expect("the query stopped");
        assert!(out[0].result.as_ref().unwrap_err().contains("interrupt"));
        drop(db);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
