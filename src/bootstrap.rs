use super::*;
use serde::Serialize;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Provider {
    Keyring,
    Local { directory: PathBuf },
    Files { directory: PathBuf },
    Systemd,
    Helper { command: Vec<String> },
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    pub client_secret: String,
    pub master_password: String,
}
impl Drop for Credentials {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.client_secret.zeroize();
        self.master_password.zeroize();
    }
}
impl Credentials {
    fn checked(self) -> Result<Self> {
        for v in [&self.client_secret, &self.master_password] {
            ensure!(
                !v.is_empty() && v.len() <= 16384 && !v.contains(['\0', '\n', '\r']),
                "expected two nonempty single-line credentials"
            );
        }
        Ok(self)
    }
}
fn keyring(c: &Config, action: &str) -> Result<Command> {
    ensure!(
        matches!(c.bootstrap, Provider::Keyring),
        "requires keyring provider"
    );
    let mut cmd = Command::new("/usr/bin/secret-tool");
    cmd.arg(action);
    if action == "store" {
        cmd.arg("--label=vws: Vaultwarden automation");
    }
    cmd.args([
        "application",
        "vws",
        "server",
        &c.server,
        "client",
        &c.client_id,
        "collection",
        &c.collection,
    ]);
    Ok(cmd)
}
pub fn store(c: &Config, creds: &Credentials) -> Result<()> {
    if let Provider::Local { directory } = &c.bootstrap {
        return local::save(directory, c, creds);
    }
    let data = Zeroizing::new(serde_json::to_vec(creds)?);
    let mut p = keyring(c, "store")?
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let result = p.stdin.take().context("no keyring pipe")?.write_all(&data);
    ensure!(
        p.wait()?.success() && result.is_ok(),
        "keyring write failed"
    );
    Ok(())
}
pub fn forget(c: &Config) -> Result<()> {
    if let Provider::Local { directory } = &c.bootstrap {
        return local::forget(directory, c);
    }
    ensure!(
        keyring(c, "clear")?
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success(),
        "record missing or keyring unavailable"
    );
    Ok(())
}
fn ask(label: &str, gui: bool) -> Result<String> {
    if !gui {
        return Ok(rpassword::prompt_password(format!("{label}: "))?);
    }
    let p = Command::new("/usr/bin/zenity")
        .args([
            "--entry",
            "--hide-text",
            "--no-markup",
            "--width=480",
            "--title=Vaultwarden Secrets • enroll service account",
            "--text",
            label,
        ])
        .stderr(Stdio::null())
        .output()?;
    ensure!(p.status.success(), "dialog cancelled or unavailable");
    let mut s = String::from_utf8(p.stdout).map_err(|_| anyhow::anyhow!("invalid input"))?;
    if s.ends_with('\n') {
        s.pop();
    }
    Ok(s)
}
pub fn prompt(c: &Config, gui: bool) -> Result<Credentials> {
    ensure!(
        matches!(c.bootstrap, Provider::Keyring | Provider::Local { .. }),
        "enroll requires keyring or local"
    );
    let mut creds = Credentials {
        client_secret: ask(
            &format!("{} on {}\nAPI client_secret only", c.email, c.server),
            gui,
        )?,
        master_password: String::new(),
    };
    creds.master_password = ask(
        &format!("{}\nService account master password", c.email),
        gui,
    )?;
    creds.checked()
}
fn file(path: &Path) -> Result<String> {
    private(path).context("check credential file permissions")?;
    let mut s = fs::read_to_string(path).context("cannot read credential file")?;
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    Ok(s)
}
fn files(dir: &Path) -> Result<Credentials> {
    ensure!(dir.is_absolute(), "credential directory must be absolute");
    Credentials {
        client_secret: file(&dir.join("client_secret"))?,
        master_password: file(&dir.join("master_password"))?,
    }
    .checked()
}
pub fn load(c: &Config) -> Result<Credentials> {
    let mut cmd = match &c.bootstrap {
        Provider::Local { directory } => return local::load(directory, c)?.checked(),
        Provider::Keyring => keyring(c, "lookup")?,
        Provider::Systemd => {
            return files(Path::new(
                &env::var_os("CREDENTIALS_DIRECTORY")
                    .context("missing systemd credentials directory")?,
            ));
        }
        Provider::Files { directory } => return files(directory),
        Provider::Helper { command } => {
            validate_target(None, command)?;
            let mut p = Command::new("/usr/bin/timeout");
            p.args(["-k", "5", "60"]).args(command);
            p
        }
    };
    let out = cmd
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .output()
        .context("credential provider unavailable")?;
    let bytes = Zeroizing::new(out.stdout);
    ensure!(
        out.status.success(),
        "credential lookup failed; check provider or run vws enroll"
    );
    let creds: Credentials =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid bootstrap JSON"))?;
    creds.checked()
}
