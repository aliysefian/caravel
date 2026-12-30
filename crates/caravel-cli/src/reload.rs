//! `caravel runserver --reload`: rebuild and restart the project's server when its files change.
//!
//! The files are polled with the standard library. A project has a few hundred of them, so a scan costs next to nothing
//! and works on every file system, network mounts and containers included.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::process::{Child, Command};
use tokio::signal::unix::{Signal as SignalStream, SignalKind, signal};
use tokio::time::{sleep, timeout};

/// Between two looks at the files.
const POLL: Duration = Duration::from_millis(500);
/// A burst of changes (a branch switch, "save all") is over when nothing changed for this long ...
const QUIET: Duration = Duration::from_millis(250);
/// ... or has lasted this long, in case something never stops writing.
const BURST: Duration = Duration::from_secs(5);
/// How long the server may take to finish its requests after SIGTERM.
const GRACE: Duration = Duration::from_secs(5);

/// Watch `project` until Ctrl-C or SIGTERM. `args` go to the project's `runserver` unchanged.
pub fn run(project: &Path, args: &[String]) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    match runtime.and_then(|runtime| runtime.block_on(watch(project, args))) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn watch(project: &Path, args: &[String]) -> std::io::Result<ExitCode> {
    // Before anything is started, so that no signal can end this process and leave a child behind.
    let mut stop = StopSignals::listen()?;
    let mut server: Option<Group> = None;
    let mut seen = scan(project);
    loop {
        // The running server stays up meanwhile: it is replaced only by one that compiles.
        let mut build = Group::cargo(project, &["build"], &[])?;
        let built = tokio::select! {
            () = stop.received() => {
                build.stop().await;
                return Ok(finish(server).await);
            }
            status = build.wait() => status?.success(),
        };
        if built {
            if let Some(old) = server.take() {
                old.stop().await;
            }
            // `cargo run` picks the binary, as without `--reload`, and then becomes it: one process, not two.
            server = Some(Group::cargo(project, &["run", "--quiet", "--", "runserver"], args)?);
        } else if server.is_some() {
            say("the build failed; the previous version is still running. Waiting for a change.");
        } else {
            say("the build failed. Waiting for a change.");
        }
        seen = loop {
            tokio::select! {
                () = stop.received() => return Ok(finish(server).await),
                now = changed(project, &seen) => break now,
                status = exited(&mut server) => {
                    let status = status?;
                    server = None;
                    match status.code() {
                        // It was asked to stop, or for `--help`; or the arguments are wrong, which no edit will change.
                        Some(code @ (0 | 2)) => return Ok(ExitCode::from(code as u8)),
                        _ => say(&format!("the server stopped ({status}). Waiting for a change.")),
                    }
                }
            }
        };
    }
}

async fn finish(server: Option<Group>) -> ExitCode {
    if let Some(server) = server {
        server.stop().await;
    }
    ExitCode::SUCCESS
}

async fn exited(server: &mut Option<Group>) -> std::io::Result<ExitStatus> {
    match server {
        Some(server) => server.wait().await,
        None => std::future::pending().await,
    }
}

fn say(message: &str) {
    eprintln!("reload: {message}");
}

/// Ctrl-C, `kill`, a closed terminal and Ctrl-\.
struct StopSignals([SignalStream; 4]);

impl StopSignals {
    fn listen() -> std::io::Result<Self> {
        Ok(Self([
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
            signal(SignalKind::hangup())?,
            signal(SignalKind::quit())?,
        ]))
    }

    async fn received(&mut self) {
        let [interrupt, terminate, hangup, quit] = &mut self.0;
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
            _ = quit.recv() => {}
        }
    }
}

/// A child in a process group of its own: signals reach everything it started (`rustc`, the linker, the server's own
/// children), and nothing of it outlives this value.
struct Group {
    child: Child,
    /// `None` once the group has been cleared.
    id: Option<Pid>,
}

impl Group {
    fn cargo(project: &Path, command: &[&str], args: &[String]) -> std::io::Result<Self> {
        let child = Command::new("cargo")
            .current_dir(project)
            .args(command)
            .args(args)
            // Not the terminal's foreground group, so it could not read from it anyway.
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| std::io::Error::new(e.kind(), format!("could not run cargo: {e}")))?;
        let id = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
        Ok(Self { child, id })
    }

    /// Cancel-safe.
    async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        let status = self.child.wait().await?;
        self.clear();
        Ok(status)
    }

    /// Returns when the process has exited, and has therefore released its port.
    async fn stop(mut self) {
        self.signal(Signal::TERM);
        if timeout(GRACE, self.child.wait()).await.is_err() {
            say(&format!("still not stopped after {} s; killing it.", GRACE.as_secs()));
        }
        self.clear();
        let _ = self.child.wait().await;
    }

    fn signal(&self, signal: Signal) {
        if let Some(id) = self.id {
            // Fails when nobody is left in the group.
            let _ = kill_process_group(id, signal);
        }
    }

    fn clear(&mut self) {
        self.signal(Signal::KILL);
        self.id = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Modification time and size of every watched file.
type Files = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;

/// Wait until the files differ from `seen` and have settled.
async fn changed(project: &Path, seen: &Files) -> Files {
    loop {
        sleep(POLL).await;
        let mut now = scan(project);
        if now == *seen {
            continue;
        }
        let started = Instant::now();
        while started.elapsed() < BURST {
            sleep(QUIET).await;
            let next = scan(project);
            if next == now {
                break;
            }
            now = next;
        }
        let differs = |a: &Files, b: &Files| -> Vec<PathBuf> {
            a.iter()
                .filter(|(path, state)| b.get(*path) != Some(state))
                .map(|(path, _)| path.clone())
                .collect()
        };
        let mut paths = differs(&now, seen);
        paths.extend(differs(seen, &now));
        paths.sort();
        paths.dedup();
        if let [first, rest @ ..] = &paths[..] {
            let more = if rest.is_empty() { String::new() } else { format!(" and {} more", rest.len()) };
            say(&format!("{}{more} changed.", first.strip_prefix(project).unwrap_or(first).display()));
        }
        return now;
    }
}

/// Files that cannot be read are left out. Symbolic links to files are followed, those to folders are not, so a loop, or
/// a link to `/`, costs nothing.
fn scan(project: &Path) -> Files {
    let mut files = Files::new();
    let mut folders = vec![project.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            if ignored(&name) {
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                // Cargo marks its target folder, wherever it is configured to be.
                let build_output = path.join("CACHEDIR.TAG").exists()
                    || (name == "target" && folder.join("Cargo.toml").exists());
                // Uploads (`caravel_http::media`) are data of the running server.
                let uploads = name == "media" && folder == project;
                if !build_output && !uploads {
                    folders.push(path);
                }
            } else if let Some(m) = std::fs::metadata(&path).ok().filter(|m| m.is_file()) {
                files.insert(path, (m.modified().ok(), m.len()));
            }
        }
    }
    files
}

/// What changes without the program changing: hidden files (`.git`, editors' swap files), backups, databases, logs, and
/// `Cargo.lock`, which the build itself writes.
fn ignored(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    let main = ["-wal", "-shm", "-journal"].iter().find_map(|s| name.strip_suffix(s)).unwrap_or(&name);
    name.starts_with(['.', '#'])
        || matches!(&*name, "node_modules" | "Cargo.lock")
        || ["~", ".tmp", ".log"].iter().any(|s| name.ends_with(s))
        || [".sqlite3", ".sqlite", ".db"].iter().any(|s| main.ends_with(s))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn scan_sees_the_sources_and_not_what_running_the_project_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("site");
        let write = |path: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        };
        let watched = [
            "Cargo.toml",
            "build.rs",
            "site.toml",
            "src/lib.rs",
            // An app may be called like this.
            "src/target/mod.rs",
            "src/media/mod.rs",
            "static/css/site.css",
            "templates/index.html",
        ];
        watched.into_iter().for_each(write);
        for path in [
            "Cargo.lock",
            "target/debug/site.rs",
            "build-output/CACHEDIR.TAG",
            "build-output/debug/a.rs",
            "node_modules/a/index.js",
            "src/node_modules/a.js",
            ".git/index",
            ".env",
            "src/.lib.rs.swp",
            "src/lib.rs~",
            "src/#lib.rs#",
            "db.sqlite3",
            "db.sqlite3-wal",
            "db.sqlite3-shm",
            "db.sqlite3-journal",
            "data/app.db",
            "data/app.db-wal",
            "server.log",
            "media/notes/scan/2026/12/a.png",
        ] {
            write(path);
        }
        // Loops, a link out of the project, a dangling link and something that blocks when it is opened.
        let link = |to: &Path, name: &str| std::os::unix::fs::symlink(to, root.join(name)).unwrap();
        link(&root, "src/loop");
        link(Path::new("."), "templates/here");
        link(Path::new("/"), "static/root");
        link(Path::new("absent"), "static/dangling.css");
        let fifo = std::process::Command::new("mkfifo").arg(root.join("src/pipe")).status().unwrap();
        assert!(fifo.success());
        fs::write(tmp.path().join("shared.css"), "x").unwrap();
        link(&tmp.path().join("shared.css"), "static/shared.css");

        let names = |files: &Files| -> Vec<String> {
            files.keys().map(|p| p.strip_prefix(&root).unwrap().to_str().unwrap().to_owned()).collect()
        };
        let before = scan(&root);
        let mut expected: Vec<_> = watched.into_iter().chain(["static/shared.css"]).collect();
        expected.sort();
        assert_eq!(names(&before), expected);

        assert_eq!(scan(&root), before);
        // The target of a link counts, and so does a removed file.
        fs::write(tmp.path().join("shared.css"), "longer").unwrap();
        assert_ne!(scan(&root), before);
        fs::remove_file(root.join("templates/index.html")).unwrap();
        assert!(!names(&scan(&root)).contains(&"templates/index.html".to_owned()));
        assert!(scan(&root.join("absent")).is_empty());
    }
}
