//! Linux launcher for a dedicated, collection-scoped Password Manager account.
mod bootstrap;
mod local;
mod provision;
mod sync;
mod vault;
use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(
    name = "vws",
    version,
    about = "Vaultwarden Secrets — pass one field from a shared collection to a trusted command"
)]
struct Args {
    /// Private TOML configuration (default ~/.config/vws/config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Request one synchronization per app through the restricted host helper
    Sync(sync::Request),
    /// Run scheduled checks through the same helper
    Daemon(sync::Daemon),
    #[command(hide = true)]
    Deliver { socket: PathBuf },
    /// Manage workload identities with Terraform and remote state
    Provision(provision::Options),
    /// Verify identity and collection scope without printing item data
    Check,
    /// Verify both credentials before storing them in the configured keyring or local store
    Enroll {
        #[arg(long)]
        gui: bool,
    },
    /// Delete the stored credentials (does not revoke credentials)
    Forget,
    /// List IDs and names in the allowed collection; names may be sensitive
    List,
    /// Deliver one field to a trusted absolute executable via stdin or an environment variable
    Run {
        alias: String,
        #[arg(long)]
        env: Option<String>,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: String,
    email: String,
    client_id: String,
    organization: String,
    collection: String,
    bw: PathBuf,
    bootstrap: bootstrap::Provider,
    #[serde(default)]
    items: BTreeMap<String, Item>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: String,
    field: Field,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Field {
    Password,
    Username,
    Notes,
}

fn id(s: &str) -> Result<()> {
    ensure!(
        uuid::Uuid::parse_str(s).is_ok_and(|u| !u.is_nil() && u.to_string() == s),
        "expected a canonical nonzero UUID"
    );
    Ok(())
}
fn private(path: &Path) -> Result<()> {
    let m = fs::metadata(path).context("file unavailable")?;
    // SAFETY: geteuid has no preconditions.
    ensure!(
        m.is_file()
            && m.mode() & 0o077 == 0
            && (m.uid() == unsafe { libc::geteuid() } || m.uid() == 0),
        "expected a private regular file, mode 0400 or 0600, owned by current user or root"
    );
    Ok(())
}
impl Config {
    fn read(path: &Path) -> Result<Self> {
        private(path).context("check config path and permissions")?;
        let c: Self = toml::from_str(&fs::read_to_string(path)?).map_err(|_| {
            anyhow::anyhow!("invalid TOML or unknown configuration field; see examples")
        })?;
        let u = url::Url::parse(&c.server).context("invalid origin")?;
        ensure!(
            u.scheme() == "https" && u.origin().ascii_serialization() == c.server,
            "use a canonical HTTPS origin without credentials, path or trailing slash"
        );
        ensure!(
            c.bw.is_absolute() && c.bw.is_file(),
            "bw must be an absolute path to the CLI"
        );
        ensure!(c.email.contains('@'), "missing account email");
        id(c.client_id
            .strip_prefix("user.")
            .context("expected a personal user.* client ID")?)?;
        id(&c.organization)?;
        id(&c.collection)?;
        for item in c.items.values() {
            id(&item.id)?;
        }
        Ok(c)
    }
}

fn validate_target(name: Option<&str>, cmd: &[String]) -> Result<()> {
    ensure!(
        cmd.first().is_some_and(|s| Path::new(s).is_absolute()),
        "use an absolute executable after --"
    );
    if let Some(n) = name {
        ensure!(
            n.starts_with("VWS_")
                && n.len() > 4
                && n.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'),
            "use VWS_NAME for environment delivery"
        );
    }
    Ok(())
}
fn launch(cmd: &[String], name: Option<&str>, value: Zeroizing<String>) -> Result<i32> {
    let mut child = Command::new(&cmd[0]);
    child
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(&cmd[1..]);
    if let Some(n) = name {
        ensure!(
            !value.contains('\0'),
            "field cannot be delivered in an environment variable"
        );
        child.env(n, value.as_str());
        return Err(child.exec().into());
    }
    let mut process = child
        .stdin(Stdio::piped())
        .spawn()
        .context("cannot launch target")?;
    let result = process
        .stdin
        .take()
        .context("stdin unavailable")?
        .write_all(value.as_bytes());
    drop(value);
    let status = process.wait()?;
    result.context("target closed stdin")?;
    use std::os::unix::process::ExitStatusExt;
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}
fn main() -> Result<std::process::ExitCode> {
    // SAFETY: valid rlimit pointer; restrict this process and descendants only.
    unsafe {
        libc::umask(0o077);
        ensure!(
            libc::setrlimit(
                libc::RLIMIT_CORE,
                &libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0
                }
            ) == 0,
            "cannot disable core dumps"
        );
    }
    let a = Args::parse();
    match &a.action {
        Action::Sync(req) => return req.run().map(|_| std::process::ExitCode::SUCCESS),
        Action::Daemon(d) => return d.run().map(|_| std::process::ExitCode::SUCCESS),
        Action::Deliver { socket } => {
            return sync::deliver(socket).map(|_| std::process::ExitCode::SUCCESS);
        }
        _ => {}
    }
    if let Action::Provision(options) = a.action {
        ensure!(
            a.config.is_none(),
            "use provision --dir instead of --config"
        );
        return provision::run(options);
    }
    let path = match a.config {
        Some(p) => p,
        None => PathBuf::from(env::var_os("HOME").context("pass --config")?)
            .join(".config/vws/config.toml"),
    };
    let cfg = Config::read(&path)?;
    if matches!(a.action, Action::Forget) {
        bootstrap::forget(&cfg)?;
        eprintln!("Removed stored credentials.");
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if let Action::Run {
        alias,
        env,
        command,
    } = &a.action
    {
        validate_target(env.as_deref(), command)?;
        ensure!(cfg.items.contains_key(alias), "unknown item alias");
    }
    let enroll = matches!(a.action, Action::Enroll { .. });
    let creds = match &a.action {
        Action::Enroll { gui } => bootstrap::prompt(&cfg, *gui)?,
        _ => bootstrap::load(&cfg)?,
    };
    let mut session = vault::Vault::open(&cfg, &creds)?;
    if enroll {
        bootstrap::store(&cfg, &creds)?;
        eprintln!("Verified and saved with the configured provider.");
    }
    drop(creds);
    let value = match &a.action {
        Action::Run { alias, .. } => Some(session.get(&cfg.items[alias])?),
        Action::List => {
            session.list()?;
            None
        }
        _ => {
            eprintln!(
                "OK: verified account, fresh sync, one organization and one assigned collection."
            );
            None
        }
    };
    session.close()?;
    drop(session);
    if let (Action::Run { command, env, .. }, Some(s)) = (a.action, value) {
        return Ok(std::process::ExitCode::from(
            launch(&command, env.as_deref(), s)? as u8,
        ));
    }
    Ok(std::process::ExitCode::SUCCESS)
}
