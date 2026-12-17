//! Operator-only provisioning. Workloads use the regular CLI, never Terraform.
use super::*;
use serde_json::Value;
use std::process::ExitCode;

const MODULE: &str = include_str!("../provisioning/main.tf");
const LOCK: &str = include_str!("../provisioning/provider.lock.hcl");
const EXAMPLE: &str = include_str!("../provisioning/terraform.tfvars.example");

#[derive(clap::Args)]
pub(crate) struct Options {
    /// Dedicated directory for operator inputs and Terraform metadata
    #[arg(long, default_value = ".vws-provision")]
    dir: PathBuf,
    #[command(subcommand)]
    command: Op,
}
#[derive(Subcommand)]
enum Op {
    /// Initialize a remote backend without overwriting operator inputs
    Init {
        #[arg(
            long,
            conflicts_with = "s3_bucket",
            required_unless_present = "s3_bucket"
        )]
        pg_schema: Option<String>,
        #[arg(long,requires_all=["s3_key","region"])]
        s3_bucket: Option<String>,
        #[arg(long, requires = "s3_bucket")]
        s3_key: Option<String>,
        #[arg(long, requires = "s3_bucket")]
        region: Option<String>,
    },
    /// Show changes without saving a plan
    Plan,
    /// Apply after Terraform's interactive approval
    Apply {
        #[arg(long)]
        auto_approve: bool,
    },
    /// Display last applied identity metadata from remote state
    Status,
    /// Write one confirmed workload profile without credentials
    Profile {
        service: String,
        #[arg(long)]
        out: PathBuf,
        /// Required for invited users; use their personal user.UUID
        #[arg(long)]
        client_id: Option<String>,
        #[arg(long, default_value = "/usr/local/bin/bw")]
        bw: PathBuf,
        /// Use /run/secrets instead of the local encrypted store
        #[arg(long)]
        mounted: bool,
    },
}
fn backend(op: &Op) -> Result<String> {
    if let Op::Init {
        pg_schema: Some(schema),
        ..
    } = op
    {
        ensure!(
            !schema.is_empty()
                && schema.len() <= 63
                && schema.starts_with(|c: char| c.is_ascii_lowercase())
                && schema
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "use a lowercase PostgreSQL schema identifier"
        );
        Ok(format!(
            "terraform {{\n  backend \"pg\" {{\n    schema_name = \"{schema}\"\n  }}\n}}\n"
        ))
    } else if let Op::Init {
        s3_bucket: Some(bucket),
        s3_key: Some(key),
        region: Some(region),
        ..
    } = op
    {
        for s in [bucket, key, region] {
            ensure!(
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b)),
                "invalid S3 argument"
            );
        }
        ensure!(
            !bucket.contains('/')
                && !region.contains('/')
                && !key.starts_with('/')
                && !key.ends_with('/'),
            "invalid bucket, region or key"
        );
        Ok(format!(
            "terraform {{\n  backend \"s3\" {{\n    bucket = \"{bucket}\"\n    key = \"{key}\"\n    region = \"{region}\"\n    encrypt = true\n    use_lockfile = true\n  }}\n}}\n"
        ))
    } else {
        bail!("select a PostgreSQL or S3 backend")
    }
}

fn create(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("cannot create {} (will not overwrite)", path.display()))?;
    f.write_all(text.as_bytes())?;
    Ok(())
}
fn generate(dir: &Path, op: &Op) -> Result<()> {
    let settings = backend(op)?;
    if !dir.exists() {
        fs::create_dir_all(dir)?;
    }
    for (name, data) in [
        ("backend.tf", settings.as_str()),
        ("main.tf", MODULE),
        (".terraform.lock.hcl", LOCK),
        ("terraform.tfvars.example", EXAMPLE),
    ] {
        let path = dir.join(name);
        if path.exists() {
            ensure!(
                fs::read_to_string(&path)? == data,
                "{name} differs; use a clean directory and verify backend identity"
            );
        } else {
            create(&path, data)?;
        }
    }
    Ok(())
}
fn verify(dir: &Path, init: bool) -> Result<()> {
    for k in env::vars_os().map(|(k, _)| k) {
        let k = k.to_string_lossy();
        ensure!(
            !k.starts_with("TF_CLI_ARGS")
                && !matches!(
                    k.as_ref(),
                    "TF_DATA_DIR"
                        | "TF_LOG"
                        | "TF_LOG_PROVIDER"
                        | "TF_LOG_CORE"
                        | "TF_LOG_PATH"
                        | "TF_WORKSPACE"
                ),
            "unset {k} before provisioning"
        );
    }
    ensure!(
        !dir.join("terraform.tfstate.d").exists(),
        "unexpected local workspaces"
    );
    for entry in fs::read_dir(dir)? {
        let file = entry?.file_name();
        let n = file.to_string_lossy();
        ensure!(
            !n.contains(".tfstate")
                && (!n.ends_with(".tf") || matches!(n.as_ref(), "main.tf" | "backend.tf"))
                && !n.ends_with(".tf.json"),
            "unexpected Terraform file {n}; use a dedicated provisioning directory"
        );
    }
    ensure!(
        fs::read_to_string(dir.join("main.tf"))? == MODULE
            && fs::read_to_string(dir.join(".terraform.lock.hcl"))? == LOCK,
        "module or provider lock mismatch; use provision init in a clean directory"
    );
    let settings = fs::read_to_string(dir.join("backend.tf"))?;
    let kind = if settings.starts_with("terraform {\n  backend \"pg\" {\n") {
        "pg"
    } else if settings.starts_with("terraform {\n  backend \"s3\" {\n") {
        "s3"
    } else {
        bail!("unsupported backend")
    };
    if kind == "pg" {
        ensure!(
            env::var("PG_CONN_STR").is_ok_and(|v| !v.is_empty()),
            "set PG_CONN_STR to the provisioner's PostgreSQL connection URI"
        );
    }
    if !init {
        let metadata: Value = serde_json::from_slice(
            &fs::read(dir.join(".terraform/terraform.tfstate"))
                .context("run provision init first")?,
        )?;
        ensure!(
            metadata["backend"]["type"] == kind,
            "remote backend not initialized"
        );
        ensure!(
            !dir.join(".terraform/environment").exists()
                || fs::read_to_string(dir.join(".terraform/environment"))?.trim() == "default",
            "use one backend per deployment and the default workspace"
        );
    }
    Ok(())
}

fn profile(
    row: &Value,
    client: Option<String>,
    bw: &Path,
    out: &Path,
    mounted: bool,
) -> Result<()> {
    ensure!(
        row["status"] == "Confirmed",
        "missing or unconfirmed identity; apply and check status"
    );
    let known = row["client_id"].as_str();
    let chosen = client
        .as_deref()
        .or(known)
        .context("supply --client-id user.UUID for invited users")?;
    ensure!(
        known.is_none_or(|v| v == chosen),
        "client ID does not match registration"
    );
    id(chosen.strip_prefix("user.").context("expected user.UUID")?)?;
    ensure!(bw.is_absolute(), "use absolute bw path");
    let mut table = toml::Table::new();
    for name in ["server", "email", "organization", "collection"] {
        let value = row[name].as_str().context("missing profile attribute")?;
        if matches!(name, "organization" | "collection") {
            id(value)?;
        }
        table.insert(name.into(), value.into());
    }
    table.insert("client_id".into(), chosen.into());
    table.insert("bw".into(), bw.to_str().context("invalid CLI path")?.into());
    let mut provider = toml::Table::new();
    let store = if mounted {
        "/run/secrets".to_owned()
    } else {
        format!(
            "{}.store",
            std::path::absolute(out)?
                .to_str()
                .context("invalid profile path")?
        )
    };
    provider.insert(
        "type".into(),
        (if mounted { "files" } else { "local" }).into(),
    );
    provider.insert("directory".into(), store.into());
    table.insert("bootstrap".into(), provider.into());
    create(out, &toml::to_string(&table)?)
}

pub(crate) fn run(options: Options) -> Result<ExitCode> {
    let dir = options.dir;
    let op = options.command;
    let init = matches!(op, Op::Init { .. });
    if init {
        generate(&dir, &op)?;
    }
    verify(&dir, init)?;
    let mut tf = Command::new("terraform");
    tf.current_dir(&dir);
    match op {
        Op::Init { .. } => {
            tf.args(["init", "-input=false", "-lockfile=readonly"]);
        }
        Op::Plan | Op::Apply { .. } => {
            ensure!(
                dir.join("terraform.tfvars").is_file(),
                "copy terraform.tfvars.example to terraform.tfvars and edit it first"
            );
            tf.arg(if matches!(op, Op::Plan) {
                "plan"
            } else {
                "apply"
            })
            .args(["-lock-timeout=60s", "-parallelism=1"]);
            if matches!(op, Op::Apply { auto_approve: true }) {
                tf.arg("-auto-approve");
            }
        }
        Op::Status | Op::Profile { .. } => {
            let result = tf.args(["output", "-json", "profiles"]).output()?;
            ensure!(
                result.status.success(),
                "no readable profiles output; check backend access and apply first"
            );
            let rows: Value = serde_json::from_slice(&result.stdout)?;
            if let Op::Profile {
                service,
                out,
                client_id,
                bw,
                mounted,
            } = op
            {
                profile(&rows[&service], client_id, bw.as_path(), &out, mounted)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            }
            return Ok(ExitCode::SUCCESS);
        }
    }
    Err(tf.exec().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use serde_json::json;
    fn options(args: &[&str]) -> Result<Op> {
        let parsed = Args::try_parse_from(
            ["vws", "provision", "init"]
                .into_iter()
                .chain(args.iter().copied()),
        )?;
        let Action::Provision(p) = parsed.action else {
            unreachable!()
        };
        Ok(p.command)
    }
    #[test]
    fn remote_only() {
        Args::command().debug_assert();
        assert!(options(&[]).is_err());
        assert!(options(&["--s3-bucket", "test"]).is_err());
        assert!(backend(&options(&["--pg-schema", "bad\nstring"]).unwrap()).is_err());
        let op = options(&[
            "--s3-bucket",
            "test-bucket",
            "--s3-key",
            "prod/state",
            "--region",
            "us-east-1",
        ])
        .unwrap();
        let s = backend(&op).unwrap();
        assert!(s.contains("use_lockfile = true") && s.contains("encrypt = true"));
    }
    #[test]
    fn no_retargeting() {
        let d = tempfile::tempdir().unwrap();
        let op = options(&["--pg-schema", "test_env"]).unwrap();
        generate(d.path(), &op).unwrap();
        generate(d.path(), &op).unwrap();
        assert!(generate(d.path(), &options(&["--pg-schema", "other"]).unwrap()).is_err());
        assert!(!d.path().join("terraform.tfstate").exists());
    }
    #[test]
    fn export_confirmed_only() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("profile.toml");
        let uuid = "10000000-0000-4000-8000-000000000002";
        let cid = format!("user.{uuid}");
        let mut row = json!({"server":"https://example.invalid","collection":uuid,"organization":uuid,"email":"test@example.invalid","client_id":cid});
        let export = |row: &Value| profile(row, None, Path::new("/bin/true"), &file, true);
        for status in ["Accepted", "Invited", "Revoked"] {
            row["status"] = json!(status);
            assert!(export(&row).is_err());
        }
        row["status"] = json!("Confirmed");
        assert!(
            profile(
                &row,
                Some("user.wrong".into()),
                Path::new("/bin/true"),
                &file,
                true
            )
            .is_err()
        );
        export(&row).unwrap();
        assert_eq!(Config::read(&file).unwrap().client_id, cid);
        assert!(export(&row).is_err());
    }
}
