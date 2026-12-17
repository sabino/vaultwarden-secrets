# Validation and release checklist

## Recorded development results

The development machine ran Linux x86-64, Rust 1.98, Bitwarden Password Manager CLI 2026.11.2 (standard Linux build) and a disposable Vaultwarden 1.37.1 container. The HTTPS test endpoint listened only on loopback and used a throwaway test CA. No real user credentials were required.

| Check | Result |
|---|---|
| Cargo formatting, Clippy, CLI regression suite | Passed |
| Fresh API login, unlock and sync | Passed with one targeted migration retry |
| Login in a single permitted collection | Listed, selected and verified via stdin and environment |
| Same user's personal item | Rejected by the launcher |
| Item in unassigned collection | Not retrievable through bw |
| Revoked test membership | Launch refused after sync |
| Keyring enroll → use in another process → forget | Passed with isolated D-Bus and GNOME Keyring. Lookup failed after removal as expected. |
| Linux systemd user service with LoadCredential | Check passed |
| Docker image with separately mounted CLI, private files, read-only root and dropped capabilities | Field matched |
| Docker stack config and Kubernetes 1.34 Job schema | Validated locally. No cluster deployment. |
| Cloud helpers | JSON contract tested with a stub. No live cloud IAM tests. |

The tested CLI attempts a key ID backfill that can return HTTP 404 on Vaultwarden. vws retries unlock **once** only when stderr includes both key_id_backfill and 404. It uses the same isolated profile. A second error, missing permission, network outage or other login failure stops the job. This behavior is version-specific. Retest when upgrading either component. The systemd cold check took about 14 seconds and peaked around 161 MiB in this environment. Allow headroom and account for rate limits.

## Repeat offline regression checks

Run on Linux with Rust, GNU coreutils, /bin/sh and writable /dev/shm. Fetch dependencies with Cargo first. Fixtures generate artificial records and never contact a real vault.

~~~sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
docker stack config -c examples/swarm.yml >/dev/null
~~~

The tests include a child marker that must never be created on a failed check, stale identity, extra organization, wrong collection, explicit permission drift, deleted item, multiple collection IDs, wrong type, malformed response, missing field, failed logout and unsafe file modes.

## Repeat end-to-end tests

Use an isolated test server with a trusted TLS certificate and the same versions as your target. Use disposable data throughout. Keep the real account and personal vault out of the exercise.

1. Create a test user, an owner, a test organization and two collections. Give the test user View items for just one collection. Create a login in each collection, plus a private login in the test user's own vault. Use distinct synthetic values.
2. Configure the user as described in the README. Enroll, run check in a new process, then list. Expect only the permitted login. Configure three aliases with the respective IDs.
3. For the permitted login, set the artificial password to test-only:allowed. Run the following. A real secret must never appear in a command line.

~~~sh
vws run pilot -- /usr/bin/python3 -c 'import sys; assert sys.stdin.buffer.read()==b"test-only:allowed"'
vws run pilot --env VWS_DEMO -- /bin/sh -c 'test "$VWS_DEMO" = test-only:allowed'
! vws run private -- /bin/true
! vws run outside -- /bin/true
~~~

4. Change the artificial value and run again with a new expected marker. Remove the membership and confirm a new run fails. Test outage behavior and key rotation before production. Confirm CoreDNS, TLS, systemd hardening or cluster policy on the actual deployment.
5. Run forget before removing the test config. Destroy the disposable server and provider inputs after testing. Review logs using only artificial markers.

## Version 0.2.0

The local provider adds three Rust tests covering rotation, ciphertext integrity, profile binding, permissions, file links and removal. Run `cargo build --locked && python3 tests/headless.py target/debug/vws` with Python 3.11+ for a terminal lifecycle test using the synthetic bw fixture, fresh processes and an empty environment. The Swarm probe was also exercised on a live single-node Linux manager with disposable data. It validates task scheduling, mounts and binary execution; use the separate account check to verify authentication.

## Version 0.3.0

The operator tests use a pinned Vaultwarden provider and mock data. In a temporary copy of provisioning, copy provider.lock.hcl to .terraform.lock.hcl, then run terraform init -backend=false -lockfile=readonly, terraform validate and terraform test. Never run terraform apply directly in that template directory. Use the CLI to install a remote backend.

For the real integration test, use an isolated disposable Linux Docker host, a local Docker daemon, Python 3.11+, Bash, OpenSSL, curl, Terraform 1.17.3 and the official Linux bw 2026.11.2 on PATH. The script starts a loopback-only Vaultwarden 1.37.1 server and PostgreSQL 17 database on dynamic ports. It enables registration only inside this mail-free test instance. Run with no production secrets or untrusted local users. It downloads container images and the Terraform provider. The test takes several minutes.

~~~sh
cargo build --locked --release
tests/e2e/run.sh target/release/vws
~~~

The harness creates a temporary TLS certificate and pins it for the test CLI. Separate seed and fixture schemas contain disposable data. Only the fixture schema manages synthetic login items, which Terraform records in state. The production module never does this. The harness registers two users, verifies that a fresh client sees zero drift, checks seven generated credential markers against the provisioning state, exports profiles, enrolls with a pseudo-terminal and verifies the two permitted and two forbidden reads. It then revokes one account and checks both users again. The SMTP invitation path and live cloud infrastructure require separate environment-specific checks. The harness removes its containers and private temporary directory on normal exit.
