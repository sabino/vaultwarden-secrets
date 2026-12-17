//! A private health probe. One fresh connection per check. Never report credentials.
use serde::Deserialize;
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
};
#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}
fn probe() -> bool {
    let Some(raw) = env::var("PILOT_LOGIN")
        .ok()
        .or_else(|| fs::read_to_string("/run/secrets/pilot-login").ok())
    else {
        return false;
    };
    let Ok(login) = serde_json::from_str::<Login>(&raw) else {
        return false;
    };
    if !matches!(login.username.as_str(), "pilot_a" | "pilot_b")
        || login.password.is_empty()
        || login.password.contains('\0')
    {
        return false;
    }
    let output = Command::new("/usr/bin/psql")
        .env_clear()
        .env("PGPASSWORD", login.password)
        .env("PGCONNECT_TIMEOUT", "3")
        .args([
            "-X",
            "-w",
            "-At",
            "-h",
            "srv-captain--vws-test-db",
            "-U",
            &login.username,
            "-d",
            "pilot",
            "-c",
            "SELECT session_user, marker FROM public.probe",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    output.is_ok_and(|o| {
        o.status.success() && o.stdout == format!("{}|ready\n", login.username).as_bytes()
    })
}
fn main() {
    if env::args().nth(1).as_deref() == Some("check") {
        std::process::exit(if probe() { 0 } else { 1 })
    }
    let listener = TcpListener::bind("127.0.0.1:8080").expect("loopback");
    for mut stream in listener.incoming().flatten() {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
        let mut req = [0; 512];
        if stream.read(&mut req).is_err() {
            continue;
        }
        let ok = req.starts_with(b"GET /health ") && probe();
        let code = if ok { "200 OK" } else { "503 Unavailable" };
        let _ = write!(
            stream,
            "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{{\"authenticated\":{ok}}}"
        );
    }
}
