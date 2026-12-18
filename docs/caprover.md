# CapRover integration pilot

This preview targets private, single-manager Linux applications on CapRover 1.17. It has no public control port. Keep it isolated from production. The helper is privileged code with access to Docker and a CapRover administrator token. Review it before installation.

## Execution paths

- Run `vws sync demo` manually or from a timer. Use `vws daemon --interval 900 demo` for a long-lived scheduler. Use only one scheduler. Both commands use the same Rust client and accept --socket. They receive status strings only.
- The [Python host adapter](../integrations/caprover/helper.py) uses one lock per app, coalesces requests and serializes approved writes. It accepts only sync requests from UID 10001 or root and gate requests from root. A local job with the per-app Swarm inputs starts the official bw CLI through vws. The job sends one field over a unique temporary Unix socket and exits. The host helper handles plaintext in memory. The daemon does not receive it.
- The [deployment gate](../integrations/caprover/predeploy.js) checks the proposed secret ID or environment value digest against the helper. An update made by the helper carries a pending binding to avoid recursion. A changed secret on an outside deployment blocks the stale update and schedules a separate sync. Check live tasks and retry the deployment. Avoid overlapping app definition edits.
- The helper records binding, digest, mode and last sync time under /var/lib/vws. Treat digests as sensitive. For an unavailable vault, reuse a matching binding only within freshness (seconds, default 86400) unless strict is true. An authorization failure alone cannot authorize fallback. Set revoked in policy and restart the helper when suspending a service. That flag overrides the grace period. With stop_on_revoke enabled the next sync also scales the service down. allow_helper_outage defaults to false; the optional gate fallback uses a previously written approval file which cannot learn about a new revocation while disconnected.
- Check systemd logs for failed fetches, cached results and rollbacks. The current alert destination is the system journal. No external paging integration is included.

## Pilot environment

Build the launcher with `docker build -t vws-local:0.4.1 .` and the diagnostic app with `docker build --target pilot -t vws-pilot:0.4.0 .`. Install a verified compatible bw at /opt/vws/bw. Restrict writes to images, helper, config and installation paths to the operator. Supply a short-lived CapRover session token at /etc/vws/token (root, 0600) through a private channel. Renew it before expiration. Do not mount this file in the daemon.

Install helper.py in /opt/vws, predeploy.js and policy.json in /etc/vws, and [the systemd unit](../integrations/caprover/vws-helper.service) under /etc/systemd/system. Mount /captain/vws, owned by root and group 10001 with mode 0750, read-only at /run/vws in the scheduler. Captain needs its normal /captain bind. Use user and group 10001 for the scheduler. The socket is group writable. Keep other containers and users outside that group and mount.

Example operator policy for an existing private app with a single replica:

~~~json
{
  "captain": "captain.example.org",
  "node": "MANAGER_NODE_ID",
  "apps": {
    "vws-test": {
      "service": "vws-test",
      "vault": "https://vault.example.org",
      "alias": "login",
      "inputs": {
        "config.toml": "demo_config_v1",
        "client_secret": "demo_secret_v1",
        "master_password": "demo_master_v1"
      },
      "mode": "swarm",
      "file": "pilot-login",
      "key": "PILOT_LOGIN",
      "freshness": 86400,
      "check": ["/usr/local/bin/probe", "check"],
      "probe_image": "vws-pilot:0.4.0",
      "probe_network": "vws-pilot"
    }
  }
}
~~~

The three inputs are per-app [Swarm bootstrap files](deployment.md). Use a dedicated account with one view-only collection. For this probe choose a secure note containing a JSON object with username and password. Configure the login alias to retrieve its notes field. This delivers both values together. For an application consuming a single password, use its login password field. Swarm mode mounts the field as a file. Environment mode deliberately persists it in CapRover app settings and the Docker service specification. Keep build and runtime access in mind. A zero-replica app needs explicit initial_start authorization to start during sync.

Use a dedicated private PostgreSQL service with alias srv-captain--vws-test-db, database pilot and table public.probe with one marker value ready. Grant pilot_a and pilot_b only CONNECT, schema USAGE and SELECT via a shared NOLOGIN role. Configure password authentication. The probe uses a new psql process for each check and validates session_user and the marker. Rotation is external. To test alternating logins, pre-stage the other role and update the note. For single-role replacement, change the database password separately, then update the note. Never roll back to a compromised login; mark retired in the policy first. The rollback check runs in a separate short-lived Swarm task with the previous secret before attempting restoration. If it cannot authenticate, operator intervention is required.

## Limits and verification

The adapter supports one managed binding per app and JSON service overrides. It expects an app-specific check command and a file-capable probe image for rollback. Its fixture option is for disposable transport testing only. The hook runs after build. Direct Docker updates, removal of the hook by an administrator and native Swarm rollback bypass it. CapRover can persist desired settings before a denied rollout. Review those settings before retrying. A failed rollout can require manual cleanup. The helper cannot attest to application code, erase leaked secrets or invalidate credentials at their destination.

Run `python3 -m unittest discover -s integrations/caprover` and `cargo test --locked`. Before enrolling another app, exercise both delivery modes, authorization failures, tight and long freshness limits, overlapping triggers and each deployment path on disposable credentials. Check the application and live tasks, not just the build result.

## Device identity and login alerts

Since 0.4.1 the host helper creates a random UUID per enrolled app under /var/lib/vws/APP.device. Keep that directory persistent, root-owned and private. Each fetch receives only its own ID under the temporary read-only delivery mount. A new CLI profile is still created for each job and discarded at logout. No vault cache, refresh token or session key is reused.

The first login from a new worker should generate a new-device notification. Later jobs use the same installation ID. Keep real login alerts enabled. Give separate managers independent IDs. When replacing or retiring an installation, remove its server-side device authorization and start with a new ID. Never commit an ID, clone another device or derive one from a public identifier.

Standalone jobs can set VWS_DEVICE_ID_FILE to an absolute path to a private, mode-0400 file containing a random UUIDv4. Generate it once per worker, for example with uuidgen --random in a private directory with umask 077. Without this option standalone jobs continue to use disposable identities. The integration checks the bw profile field global_applicationId_appId before login and fails closed if the configured file or the expected field is missing. This field is internal to bw. Recheck compatibility on upgrades. Tested with bw 2026.11.2.
