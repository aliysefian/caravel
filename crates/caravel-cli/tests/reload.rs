//! `caravel runserver --reload` with real processes: the real `cargo` building a small project without dependencies, whose
//! server records every start. `scaffold_e2e` does the same with a generated project.
#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const MAIN: &str = r#"
use std::io::{Read, Write};

const VERSION: &str = "one";
const STUBBORN: bool = false;

unsafe extern "C" {
    fn signal(number: i32, handler: usize) -> usize;
}

fn record(line: String) {
    let path = std::env::var_os("RECORD").unwrap();
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    file.write_all((line + "\n").as_bytes()).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if STUBBORN {
        unsafe { signal(15, 1) };
    }
    let child = std::process::Command::new("sleep").arg("1000").spawn().unwrap();
    record(format!("start {} {} {}", std::process::id(), child.id(), args.join(" ")));
    let listener = match std::net::TcpListener::bind(&args[2]) {
        Ok(listener) => listener,
        Err(e) => {
            record(format!("busy {e}"));
            std::process::exit(1);
        }
    };
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let _ = stream.read(&mut [0; 1024]);
        let _ = write!(stream, "HTTP/1.0 200 OK\r\n\r\n{VERSION} {}", include_str!("../static/site.css"));
    }
}
"#;

struct Watcher {
    dir: tempfile::TempDir,
    process: Child,
    addr: String,
}

/// A project in `<dir>/site`, watched, after `prepare` changed it.
fn watch(args: &[&str], prepare: impl FnOnce(&Path)) -> Watcher {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("site");
    for folder in ["src", "static"] {
        fs::create_dir_all(project.join(folder)).unwrap();
    }
    let manifest = "[package]\nname = \"site\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n";
    fs::write(project.join("Cargo.toml"), manifest).unwrap();
    fs::write(project.join("src/main.rs"), MAIN).unwrap();
    fs::write(project.join("static/site.css"), "plain").unwrap();
    prepare(&project);
    let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let output = fs::File::create(dir.path().join("output")).unwrap();
    let process = Command::new(env!("CARGO_BIN_EXE_caravel"))
        .current_dir(&project)
        .env("RECORD", dir.path().join("record"))
        .env("CARGO_TARGET_DIR", project.join("target"))
        // CI sets these for the workspace: they would refuse the unreachable code below and colour the messages.
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_TERM_COLOR", "never")
        .args(["runserver", "--addr", &addr, "--reload"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    Watcher { dir, process, addr }
}

fn wait_for(what: &str, limit: u64, mut done: impl FnMut() -> bool) -> Result<(), String> {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > Duration::from_secs(limit) {
            return Err(format!("timed out waiting for {what}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// A zombie nobody has collected yet is not running.
fn running(pid: &str) -> bool {
    let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

impl Watcher {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join("site").join(name)
    }

    fn edit(&self, name: &str, from: &str, to: &str) {
        let text = fs::read_to_string(self.path(name)).unwrap();
        assert!(text.contains(from), "{name} has no {from:?}");
        fs::write(self.path(name), text.replacen(from, to, 1)).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    /// `(server, its child)` of every start so far. A start on a port that is still taken fails the test.
    fn starts(&self) -> Vec<(String, String)> {
        let record = self.read("record");
        assert!(!record.contains("busy"), "two servers at once:\n{record}");
        let ids = |line: &str| {
            let mut words = line.split(' ').skip(1).map(str::to_owned);
            (words.next().unwrap(), words.next().unwrap())
        };
        record.lines().map(ids).collect()
    }

    fn wait(&self, what: &str, done: impl FnMut() -> bool) {
        if let Err(e) = wait_for(what, 60, done) {
            panic!("{e}\nrecord:\n{}\noutput:\n{}", self.read("record"), self.read("output"));
        }
    }

    fn wait_for_body(&self, body: &str) {
        self.wait(body, || {
            let Ok(mut stream) = TcpStream::connect(&self.addr) else { return false };
            let mut answer = String::new();
            let _ = stream.write_all(b"GET / HTTP/1.0\r\n\r\n");
            let _ = stream.read_to_string(&mut answer);
            answer.ends_with(&format!("\r\n\r\n{body}"))
        });
    }

    fn wait_for_output(&self, text: &str) {
        self.wait(text, || self.read("output").contains(text));
    }

    fn kill(&self, signal: &str) {
        let pid = self.process.id().to_string();
        assert!(Command::new("kill").args([signal, &pid]).status().unwrap().success());
    }

    fn exit(&mut self) -> ExitStatus {
        let mut status = None;
        let process = &mut self.process;
        let ended = wait_for("the watcher to exit", 20, || {
            status = process.try_wait().unwrap();
            status.is_some()
        });
        ended.unwrap_or_else(|e| panic!("{e}\n{}", self.read("output")));
        status.unwrap()
    }

    fn assert_nothing_left(&self) {
        for pid in self.starts().iter().flat_map(|(server, child)| [server, child]) {
            // Killed, but the kernel may need a moment.
            wait_for("an orphan", 5, || !running(pid)).unwrap_or_else(|e| panic!("{e}: {pid}"));
        }
        TcpListener::bind(&self.addr).expect("the port is free");
    }
}

impl Drop for Watcher {
    /// After a failed assertion, too, nothing may stay behind.
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        for line in self.read("record").lines().filter(|line| line.starts_with("start ")) {
            let _ = Command::new("kill").arg("-9").args(line.split(' ').skip(1).take(2)).output();
        }
    }
}

#[test]
fn changes_restart_the_server_and_compile_errors_do_not_stop_it() {
    let mut w = watch(&["--trusted-origin", "https://a.test"], |_| {});
    w.wait_for_body("one plain");
    let record = w.read("record");
    assert!(
        record.trim_end().ends_with(&format!("runserver --addr {} --trusted-origin https://a.test", w.addr))
    );

    // Many saves in a row are one rebuild.
    for i in 0..10 {
        fs::write(w.path(&format!("src/unused_{i}.rs")), "").unwrap();
        w.edit("src/main.rs", "VERSION: &str", "VERSION: &'static str");
        w.edit("src/main.rs", "VERSION: &'static str", "VERSION: &str");
        std::thread::sleep(Duration::from_millis(50));
    }
    w.edit("src/main.rs", "\"one\"", "\"two\"");
    w.wait_for_body("two plain");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(w.starts().len(), 2, "{}", w.read("output"));
    assert!(!running(&w.starts()[0].0) && !running(&w.starts()[0].1), "the first server is gone");

    // An embedded file.
    fs::write(w.path("static/site.css"), "fancy").unwrap();
    w.wait_for_body("two fancy");
    assert_eq!(w.starts().len(), 3);

    // A mistake: reported, and what worked goes on working.
    w.edit("src/main.rs", "\"two\"", "\"three\" oops");
    w.wait_for_output("the build failed; the previous version is still running");
    assert!(w.read("output").contains("error: expected"), "{}", w.read("output"));
    w.wait_for_body("two fancy");
    w.edit("src/main.rs", " oops", "");
    w.wait_for_body("three fancy");
    assert_eq!(w.starts().len(), 4);

    // What a running project writes is no change of the program.
    for name in ["db.sqlite3", "db.sqlite3-wal", "server.log", "target/x.rs", ".git/index"] {
        fs::create_dir_all(w.path(name).parent().unwrap()).unwrap();
        fs::write(w.path(name), "x").unwrap();
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(w.starts().len(), 4, "{}", w.read("output"));

    w.kill("-TERM");
    assert!(w.exit().success());
    w.assert_nothing_left();
}

#[test]
fn ctrl_c_a_closed_terminal_and_a_server_that_ignores_sigterm_leave_nothing_behind() {
    for (signal, stubborn) in [("-INT", false), ("-HUP", false), ("-TERM", true)] {
        let mut w = watch(&[], |project| {
            let text = MAIN.replace("STUBBORN: bool = false", &format!("STUBBORN: bool = {stubborn}"));
            fs::write(project.join("src/main.rs"), text).unwrap();
        });
        w.wait_for_body("one plain");
        if stubborn {
            // It must be gone before its successor starts, too.
            w.edit("src/main.rs", "\"one\"", "\"two\"");
            w.wait_for_body("two plain");
            assert_eq!(w.starts().len(), 2);
        }
        w.kill(signal);
        assert!(w.exit().success(), "{signal}");
        w.assert_nothing_left();
    }
}

#[test]
fn a_signal_during_a_build_stops_the_build() {
    let mut w = watch(&[], |project| {
        let slow = r#"
            fn main() {
                let pid = std::process::id();
                std::fs::write(std::env::var_os("RECORD").unwrap(), format!("start {pid} {pid}\n")).unwrap();
                std::thread::sleep(std::time::Duration::from_secs(1000));
            }"#;
        fs::write(project.join("build.rs"), slow).unwrap();
    });
    w.wait("the build script", || !w.read("record").is_empty());
    let script = w.starts()[0].0.clone();
    assert!(running(&script));
    w.kill("-TERM");
    assert!(w.exit().success());
    wait_for("the build script to end", 5, || !running(&script)).unwrap();
}

#[test]
fn a_project_that_does_not_start_is_tried_again_after_a_change() {
    let mut w = watch(&[], |project| {
        fs::write(project.join("src/main.rs"), MAIN.replace("let args", "let args oops")).unwrap();
    });
    w.wait_for_output("the build failed. Waiting for a change.");
    assert!(w.starts().is_empty());
    // It compiles, and fails when it runs (migrations are pending, a setting is wrong ...).
    let fails = MAIN.replace("if STUBBORN {", "if !STUBBORN {\n        std::process::exit(1);");
    fs::write(w.path("src/main.rs"), &fails).unwrap();
    w.wait_for_output("the server stopped (exit status: 1). Waiting for a change.");
    fs::write(w.path("src/main.rs"), MAIN).unwrap();
    w.wait_for_body("one plain");

    // Wrong arguments and `--help` end the command as they do without `--reload`.
    let usage = fails.replace("exit(1)", "exit(2)");
    fs::write(w.path("src/main.rs"), usage).unwrap();
    assert_eq!(w.exit().code(), Some(2));
    w.assert_nothing_left();
}
