//! An unprivileged client. Neither success nor failure contains credential bytes.
use super::*;
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::time::Duration;
#[derive(clap::Args)]
pub struct Request {
    /// Approved app names only. The helper owns mappings and policy.
    #[arg(required = true)]
    apps: Vec<String>,
    #[arg(long, default_value = "/run/vws/control.sock")]
    socket: PathBuf,
}
#[derive(clap::Args)]
pub struct Daemon {
    #[command(flatten)]
    request: Request,
    #[arg(long,default_value_t=900,value_parser=clap::value_parser!(u64).range(30..=604800))]
    interval: u64,
}
fn valid(app: &str) -> bool {
    !app.is_empty()
        && app.len() <= 63
        && app
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn once(app: &str, socket: &Path) -> Result<()> {
    ensure!(valid(app), "invalid app name");
    let mut conn = UnixStream::connect(socket).context("helper unavailable")?;
    conn.set_read_timeout(Some(Duration::from_secs(360)))?;
    conn.set_write_timeout(Some(Duration::from_secs(5)))?;
    writeln!(conn, "sync {app}")?;
    let mut status = String::new();
    conn.take(64).read_to_string(&mut status)?;
    match status.trim() {
        "updated" | "unchanged" | "queued" | "cached" => {
            println!("{app} {}", status.trim());
            Ok(())
        }
        "revoked" => bail!("access revoked"),
        "rollback" => bail!("rollout failed, previous credential restored"),
        _ => bail!("synchronization refused or failed; check helper journal"),
    }
}
impl Request {
    pub fn run(&self) -> Result<()> {
        ensure!(self.apps.iter().all(|a| valid(a)), "invalid app name");
        let ok = std::thread::scope(|s| {
            let jobs = self
                .apps
                .iter()
                .map(|app| {
                    s.spawn(move || match once(app, &self.socket) {
                        Ok(()) => true,
                        Err(e) => {
                            eprintln!("{app}: {e}");
                            false
                        }
                    })
                })
                .collect::<Vec<_>>();
            jobs.into_iter()
                .map(|job| job.join().unwrap_or(false))
                .fold(true, |a, b| a & b)
        });
        ensure!(ok, "one or more applications failed");
        Ok(())
    }
}
impl Daemon {
    pub fn run(&self) -> Result<()> {
        ensure!(
            self.request.apps.iter().all(|a| valid(a)),
            "invalid app name"
        );
        loop {
            if self.request.run().is_err() {
                eprintln!("vws: check failed; will retry next interval");
            }
            std::thread::sleep(Duration::from_secs(self.interval))
        }
    }
}
pub fn deliver(path: &Path) -> Result<()> {
    let mut data = Zeroizing::new(Vec::new());
    std::io::stdin().take(65537).read_to_end(&mut data)?;
    ensure!(
        !data.is_empty() && data.len() <= 65536,
        "invalid delivery size"
    );
    let mut socket = UnixStream::connect(path)?;
    socket.set_write_timeout(Some(Duration::from_secs(10)))?;
    socket.write_all(&data)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excludes_commands() {
        for name in ["", "sync foo", "../bad", "a\ngate foo", "a;id"] {
            assert!(!valid(name));
        }
    }
    #[test]
    fn protocol() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("control");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let service = std::thread::spawn(move || {
            for reply in ["updated", "unchanged", "revoked", "rollback", "unexpected"] {
                let (mut client, _) = listener.accept().unwrap();
                let mut bytes = [0; 10];
                client.read_exact(&mut bytes).unwrap();
                assert_eq!(&bytes, b"sync demo\n");
                client.write_all(reply.as_bytes()).unwrap();
            }
        });
        for ok in [true, true, false, false, false] {
            assert_eq!(once("demo", &path).is_ok(), ok);
        }
        service.join().unwrap();
    }
}
