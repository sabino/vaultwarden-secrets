use super::*;
use bootstrap::Credentials;
use serde_json::Value;
use std::process::Output;
use tempfile::TempDir;

pub struct Vault<'a> {
    cfg: &'a Config,
    profile: TempDir,
    session: Zeroizing<String>,
    logged_in: bool,
}
// Only carry the random installation ID across jobs, never a session or vault cache.
fn set_device(profile: &Path, source: &Path) -> Result<()> {
    private(source)?;
    let raw = fs::read_to_string(source)?;
    let device = raw.trim();
    id(device)?;
    ensure!(
        device.as_bytes()[14] == b'4',
        "expected a random device UUID"
    );
    let path = profile.join("data.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let slot = state
        .get_mut("global_applicationId_appId")
        .filter(|v| v.is_string())
        .context("unsupported bw profile format; refusing a new device login")?;
    *slot = Value::String(device.to_owned());
    fs::write(path, serde_json::to_vec(&state)?)?;
    Ok(())
}

impl<'a> Vault<'a> {
    fn command(&self, args: &[&str]) -> Command {
        let mut p = Command::new("/usr/bin/timeout");
        p.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.profile.path())
            .env("BITWARDENCLI_APPDATA_DIR", self.profile.path())
            .env("TMPDIR", self.profile.path())
            .env("BW_NOINTERACTION", "true")
            .current_dir(self.profile.path())
            .stdin(Stdio::null())
            .args(["-k", "5", "90"])
            .arg(&self.cfg.bw)
            .args(args);
        if !self.session.is_empty() {
            p.env("BW_SESSION", self.session.as_str());
        }
        p
    }
    fn ok(out: Output, stage: &str) -> Result<Zeroizing<Vec<u8>>> {
        let data = Zeroizing::new(out.stdout);
        ensure!(
            out.status.success(),
            "bw {stage} failed (exit {:?}); output suppressed",
            out.status.code()
        );
        Ok(data)
    }
    fn call(&self, args: &[&str]) -> Result<Zeroizing<Vec<u8>>> {
        Self::ok(self.command(args).output()?, args[0])
    }
    fn json(&self, args: &[&str]) -> Result<Value> {
        serde_json::from_slice(&self.call(args)?)
            .map_err(|_| anyhow::anyhow!("bw returned malformed JSON"))
    }
    fn verify(&self, account: bool) -> Result<()> {
        let status = self.json(&["status"])?;
        ensure!(status["serverUrl"] == self.cfg.server, "server mismatch");
        if account {
            ensure!(
                status["userEmail"] == self.cfg.email
                    && status["userId"] == self.cfg.client_id[5..],
                "service identity mismatch"
            );
        } else {
            ensure!(
                status["status"] == "unauthenticated",
                "unexpected existing session"
            );
        }
        Ok(())
    }
    pub fn open(cfg: &'a Config, creds: &Credentials) -> Result<Self> {
        let mut s = Self {
            cfg,
            profile: tempfile::Builder::new()
                .prefix("vws-")
                .tempdir_in("/dev/shm")?,
            session: Zeroizing::new(String::new()),
            logged_in: false,
        };
        s.call(&["config", "server", &cfg.server])?;
        if let Some(source) = env::var_os("VWS_DEVICE_ID_FILE") {
            set_device(s.profile.path(), Path::new(&source))?;
        }
        s.verify(false)?;
        Self::ok(
            s.command(&["login", "--apikey"])
                .env("BW_CLIENTID", &cfg.client_id)
                .env("BW_CLIENTSECRET", &creds.client_secret)
                .output()?,
            "API login",
        )?;
        s.logged_in = true;
        s.verify(true)?;
        for attempt in 0..2 {
            let out = s
                .command(&["unlock", "--passwordenv", "VWS_UNLOCK", "--raw"])
                .env("VWS_UNLOCK", &creds.master_password)
                .output()?;
            if !out.status.success()
                && attempt == 0
                && String::from_utf8_lossy(&out.stderr).contains("key_id_backfill")
                && String::from_utf8_lossy(&out.stderr).contains("404")
            {
                eprintln!("bw reported key ID migration 404; retrying unlock once.");
                continue;
            }
            let raw = Self::ok(out, "unlock")?;
            let token = std::str::from_utf8(&raw)
                .context("invalid session encoding")?
                .trim();
            ensure!(
                !token.is_empty() && !token.contains(char::is_whitespace),
                "invalid session"
            );
            s.session.push_str(token);
            break;
        }
        s.call(&["sync"])?;
        let org = s.json(&["list", "organizations"])?;
        let cols = s.json(&["list", "collections"])?;
        ensure!(
            org.as_array().is_some_and(|a| a.len() == 1) && org[0]["id"] == cfg.organization,
            "unexpected organization scope"
        );
        ensure!(
            cols.as_array().is_some_and(|a| a.len() == 1)
                && cols[0]["id"] == cfg.collection
                && cols[0]["organizationId"] == cfg.organization
                && cols[0]["readOnly"] != false
                && cols[0]["manage"] != true
                && cols[0]["hidePasswords"] != true,
            "unexpected collection scope or permissions"
        );
        Ok(s)
    }
    fn allowed(&self, v: &Value) -> bool {
        v["organizationId"] == self.cfg.organization
            && v["deletedDate"].is_null()
            && v["collectionIds"]
                .as_array()
                .is_some_and(|ids| ids.len() == 1 && ids[0] == self.cfg.collection)
    }
    pub fn list(&self) -> Result<()> {
        let items = self.json(&["list", "items", "--collectionid", &self.cfg.collection])?;
        for v in items.as_array().context("invalid items response")? {
            ensure!(self.allowed(v), "unexpected item scope");
            let uuid = v["id"].as_str().context("invalid item ID")?;
            id(uuid)?;
            println!("{}\t{:?}", uuid, v["name"].as_str().unwrap_or_default());
        }
        Ok(())
    }
    pub fn get(&self, item: &Item) -> Result<Zeroizing<String>> {
        let v = self.json(&["get", "item", &item.id])?;
        ensure!(
            self.allowed(&v) && v["id"] == item.id,
            "item identity or scope mismatch"
        );
        let value = match item.field {
            Field::Password if v["type"] == 1 => &v["login"]["password"],
            Field::Username if v["type"] == 1 => &v["login"]["username"],
            Field::Notes if v["type"] == 2 => &v["notes"],
            _ => bail!("item type mismatch"),
        };
        Ok(Zeroizing::new(
            value
                .as_str()
                .filter(|s| !s.is_empty())
                .context("field missing or empty")?
                .to_owned(),
        ))
    }
    pub fn close(&mut self) -> Result<()> {
        if self.logged_in {
            self.logged_in = false;
            self.call(&["logout"])?;
        }
        Ok(())
    }
}
impl Drop for Vault<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn only_identity_is_transferred() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("device");
        let path = d.path().join("data.json");
        let uuid = "10b994c6-bff0-4034-97e6-9f43af689802";
        fs::write(&source, uuid).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o400)).unwrap();
        fs::write(
            &path,
            r#"{"stateVersion":87,"global_applicationId_appId":"new"}"#,
        )
        .unwrap();
        set_device(d.path(), &source).unwrap();
        let actual: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            actual,
            serde_json::json!({"stateVersion":87,"global_applicationId_appId":uuid})
        );
        fs::write(&path, "{}").unwrap();
        assert!(set_device(d.path(), &source).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "{}");
    }
}
