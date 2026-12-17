use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

const USER: &str = "10000000-0000-4000-8000-000000000001";
const ORG: &str = "10000000-0000-4000-8000-000000000002";
const COL: &str = "10000000-0000-4000-8000-000000000003";
const ITEM: &str = "10000000-0000-4000-8000-000000000004";

fn write(p: &Path, txt: &str, mode: u32) {
    fs::write(p, txt).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}
struct Fixture {
    dir: TempDir,
}
impl Fixture {
    fn new(mode: &str) -> Self {
        let dir = tempdir().unwrap();
        let p = dir.path();
        let fake = include_str!("fake-bw.sh")
            .replace("MODE_HERE", mode)
            .replace("@ORG@", ORG)
            .replace("@COL@", COL)
            .replace("@USER@", USER)
            .replace("@ITEM@", ITEM);
        write(&p.join("bw"), &fake, 0o700);
        write(&p.join("master_password"), "p@ss word \n", 0o600);
        write(&p.join("client_secret"), "private-test\n", 0o400);
        let s = Self { dir };
        s.config(&format!(
            "type='files'\ndirectory='{}'",
            s.dir.path().display()
        ));
        s
    }
    fn config(&self, provider: &str) {
        let p = self.dir.path();
        write(
            &p.join("config"),
            &format!(
                r#"email="demo@example.invalid"
server="https://vault.example.invalid"
client_id="user.{USER}"
organization="{ORG}"
collection="{COL}"
bw="{}/bw"
[bootstrap]
{provider}
[items.demo]
id="{ITEM}"
field="password"
"#,
                p.display()
            ),
            0o600,
        )
    }
    fn run(&self, args: &[&str]) -> Output {
        let p = self.dir.path();
        let out = Command::new(env!("CARGO_BIN_EXE_vws"))
            .arg("--config")
            .arg(p.join("config"))
            .args(args)
            .env("CREDENTIALS_DIRECTORY", p)
            .env("BW_SESSION", "parent")
            .env("EXTRA", "parent")
            .output()
            .unwrap();
        for buf in [&out.stderr, &out.stdout] {
            for marker in [
                "private-test",
                "p@ss word",
                "session-marker",
                "field-marker",
                "notes-marker",
            ] {
                assert!(!String::from_utf8_lossy(buf).contains(marker), "leak");
            }
        }
        out
    }
    fn success(&self, args: &[&str]) {
        let o = self.run(args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
}
#[test]
fn pipe_and_exit() {
    let f = Fixture::new("ok");
    f.success(&[
        "run",
        "demo",
        "--",
        "/bin/sh",
        "-c",
        r#"test "$(cat)" = field-marker && test -z "$BW_SESSION$EXTRA$VWS_UNLOCK$BW_CLIENTSECRET""#,
    ]);
    assert!(f.dir.path().join("logout").exists());
    let out = f.run(&[
        "run",
        "demo",
        "--",
        "/bin/sh",
        "-c",
        "cat >/dev/null; exit 7",
    ]);
    assert_eq!(out.status.code(), Some(7));
}
#[test]
fn env_and_systemd() {
    let f = Fixture::new("ok");
    f.config("type='systemd'");
    f.success(&[
        "run",
        "demo",
        "--env",
        "VWS_FIRST",
        "--",
        "/bin/sh",
        "-c",
        r#"test "$VWS_FIRST" = field-marker && test -z "$BW_SESSION$EXTRA$CREDENTIALS_DIRECTORY""#,
    ]);
}
#[test]
fn helper_and_list() {
    let f = Fixture::new("ok");
    let p = f.dir.path().join("helper");
    write(
        &p,
        "#!/bin/sh\necho '{\"master_password\":\"p@ss word \",\"client_secret\":\"private-test\"}'\n",
        0o700,
    );
    f.config(&format!("type='helper'\ncommand=['{}']", p.display()));
    let o = f.run(&["list"]);
    assert!(o.status.success());
    assert_eq!(
        String::from_utf8(o.stdout).unwrap(),
        format!("{ITEM}\t\"Demo\"\n")
    );
    write(&p, "#!/bin/sh\necho private-test >&2; exit 2", 0o700);
    assert!(!f.run(&["check"]).status.success());
}
#[test]
fn rejects_bad_scope_before_launch() {
    for mode in [
        "origin",
        "identity",
        "extra",
        "wrongcol",
        "edit",
        "hidden",
        "manage",
        "personal",
        "different",
        "deleted",
        "multi",
        "empty",
        "badjson",
        "type",
        "sync",
        "logout",
        "wrongpass",
    ] {
        let f = Fixture::new(mode);
        let marker = f.dir.path().join("launched");
        let o = f.run(&[
            "run",
            "demo",
            "--",
            "/usr/bin/touch",
            marker.to_str().unwrap(),
        ]);
        assert!(!o.status.success() && !marker.exists(), "{mode}");
        if mode != "origin" {
            assert!(f.dir.path().join("logout").exists(), "{mode}");
        }
    }
}
#[test]
fn unsafe_input() {
    let f = Fixture::new("ok");
    for args in [
        vec!["run", "missing", "--", "/bin/true"],
        vec!["run", "demo", "--", "relative"],
        vec!["run", "demo", "--env", "LD_PRELOAD", "--", "/bin/true"],
    ] {
        assert!(!f.run(&args).status.success());
    }
    fs::set_permissions(
        f.dir.path().join("master_password"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(!f.run(&["check"]).status.success());
    assert!(!f.dir.path().join("logout").exists());
}
#[test]
fn limited_retry() {
    Fixture::new("migrate").success(&["check"]);
}
