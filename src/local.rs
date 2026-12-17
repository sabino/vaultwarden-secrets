//! Single-account, unattended storage. The host key must stay private.
use super::*;
use bootstrap::Credentials;
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, OsRng, Payload, rand_core::RngCore},
};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

const FORMAT: &[u8] = b"vws1";
struct Store<'a> {
    dir: &'a Path,
    context: Vec<u8>,
}
impl<'a> Store<'a> {
    fn new(dir: &'a Path, c: &Config, create: bool) -> Result<Self> {
        ensure!(
            dir.is_absolute(),
            "use an absolute directory for local credentials"
        );
        if create && !dir.try_exists()? {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let m = dir
            .symlink_metadata()
            .context("local store missing; run enroll")?;
        // SAFETY: geteuid takes no arguments.
        ensure!(
            m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == unsafe { libc::geteuid() },
            "local directory must be owned by this user with mode 0700"
        );
        let context = serde_json::to_vec(&(
            "vws1",
            &c.server,
            &c.email,
            &c.client_id,
            &c.organization,
            &c.collection,
        ))?;
        Ok(Self { dir, context })
    }
    fn read(&self, name: &str) -> Result<Zeroizing<Vec<u8>>> {
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join(name))?;
        let m = f.metadata()?;
        // SAFETY: geteuid takes no arguments.
        ensure!(
            m.is_file()
                && m.mode() & 0o077 == 0
                && m.uid() == unsafe { libc::geteuid() }
                && m.nlink() == 1,
            "unsafe local store file"
        );
        let mut data = Zeroizing::new(Vec::new());
        f.take(262145).read_to_end(&mut data)?;
        ensure!(data.len() <= 262144, "oversized local record");
        Ok(data)
    }
    fn write(&self, name: &str, data: &[u8], replace: bool) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(self.dir)?;
        tmp.write_all(data)?;
        tmp.as_file().sync_all()?;
        let path = self.dir.join(name);
        if replace {
            tmp.persist(path)?;
        } else {
            tmp.persist_noclobber(path)?;
        }
        fs::File::open(self.dir)?.sync_all()?;
        Ok(())
    }
    fn cipher(&self) -> Result<XChaCha20Poly1305> {
        let key = self
            .read("host.key")
            .context("cannot read local host key")?;
        XChaCha20Poly1305::new_from_slice(&key).map_err(|_| anyhow::anyhow!("invalid host key"))
    }
    fn decrypt(&self) -> Result<Zeroizing<Vec<u8>>> {
        let data = self
            .read("account.enc")
            .context("missing encrypted account; run enroll")?;
        ensure!(
            data.len() >= 44 && data.starts_with(FORMAT),
            "invalid local record"
        );
        self.cipher()?
            .decrypt(
                XNonce::from_slice(&data[4..28]),
                Payload {
                    msg: &data[28..],
                    aad: &self.context,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| {
                anyhow::anyhow!("local authentication failed; verify profile, key and ciphertext")
            })
    }
}
pub fn save(dir: &Path, c: &Config, creds: &Credentials) -> Result<()> {
    let s = Store::new(dir, c, true)?;
    let exists = dir.join("account.enc").try_exists()?;
    if exists {
        s.decrypt()?;
    } else if !dir.join("host.key").try_exists()? {
        let mut key = Zeroizing::new([0u8; 32]);
        OsRng
            .try_fill_bytes(&mut *key)
            .map_err(|_| anyhow::anyhow!("random source unavailable"))?;
        s.write("host.key", &*key, false)?;
    }
    let mut nonce = [0u8; 24];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| anyhow::anyhow!("random source unavailable"))?;
    let data = Zeroizing::new(serde_json::to_vec(creds)?);
    let encrypted = s
        .cipher()?
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &data,
                aad: &s.context,
            },
        )
        .map_err(|_| anyhow::anyhow!("local encryption failed"))?;
    s.write(
        "account.enc",
        &[FORMAT, &nonce, &encrypted].concat(),
        exists,
    )
}
pub fn load(dir: &Path, c: &Config) -> Result<Credentials> {
    let bytes = Store::new(dir, c, false)?.decrypt()?;
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid local account data"))
}
pub fn forget(dir: &Path, c: &Config) -> Result<()> {
    let store = Store::new(dir, c, false)?;
    store.decrypt()?;
    fs::remove_file(dir.join("account.enc"))?;
    fs::remove_file(dir.join("host.key"))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> Config {
        toml::from_str(include_str!("../examples/config.toml")).unwrap()
    }
    fn sample(v: &str) -> Credentials {
        Credentials {
            client_secret: "synthetic-api-key".into(),
            master_password: v.into(),
        }
    }
    #[test]
    fn persistence_rotation_and_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("creds");
        let c = profile();
        save(&d, &c, &sample("fake-password-01")).unwrap();
        assert_eq!(load(&d, &c).unwrap().master_password, "fake-password-01");
        let a = fs::read(d.join("account.enc")).unwrap();
        for v in ["fake-password-01", "synthetic-api-key"] {
            assert!(!a.windows(v.len()).any(|s| s == v.as_bytes()));
        }
        save(&d, &c, &sample("fake-password-02")).unwrap();
        assert_ne!(a, fs::read(d.join("account.enc")).unwrap());
        assert_eq!(load(&d, &c).unwrap().master_password, "fake-password-02");
        forget(&d, &c).unwrap();
        assert!(!d.join("host.key").exists() && !d.join("account.enc").exists());
    }
    #[test]
    fn rejects_tampering_and_profile_swap() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("creds");
        let c = profile();
        save(&d, &c, &sample("one")).unwrap();
        let mut wrong = profile();
        wrong.email = "another@example.invalid".into();
        assert!(
            load(&d, &wrong).is_err()
                && forget(&d, &wrong).is_err()
                && save(&d, &wrong, &sample("two")).is_err()
        );
        let f = d.join("account.enc");
        let mut data = fs::read(&f).unwrap();
        data[30] ^= 1;
        fs::write(&f, &data).unwrap();
        assert!(load(&d, &c).is_err() && save(&d, &c, &sample("two")).is_err());
        fs::write(&f, b"vws1").unwrap();
        assert!(load(&d, &c).is_err());
    }
    #[test]
    fn rejects_unprotected_key_and_symlink() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("creds");
        let c = profile();
        save(&d, &c, &sample("one")).unwrap();
        let k = d.join("host.key");
        fs::set_permissions(&k, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load(&d, &c).is_err());
        fs::rename(&k, d.join("other")).unwrap();
        symlink("other", &k).unwrap();
        assert!(load(&d, &c).is_err());
    }
}
