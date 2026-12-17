# Vaultwarden Secrets

[![Rust checks](https://github.com/sabino/vaultwarden-secrets/actions/workflows/test.yml/badge.svg)](https://github.com/sabino/vaultwarden-secrets/actions/workflows/test.yml) · [MIT license](LICENSE) · [Provisioning](docs/provisioning.md) · [CapRover pilot](docs/caprover.md) · [Deployment](docs/deployment.md) · [Security model](SECURITY.md)

**Vaultwarden Secrets** (`vws`) is an independent Rust launcher for Linux jobs that need a single field from a shared Vaultwarden collection. It uses the official Bitwarden Password Manager CLI (`bw`) and a dedicated user. It is unaffiliated with Vaultwarden and Bitwarden.

~~~sh
# After enrollment, pass the configured password to a trusted program on stdin.
vws run database -- /opt/app/bin/backup
~~~

Each run signs in with a fresh profile, checks the account and collection, fetches an item by UUID, then logs out before launching the program. A personal item, extra collection or wrong organization stops the launch. The child receives the selected field on stdin by default. You can opt into a `VWS_*` environment variable instead.

**Where it fits.** Use it at startup or in a scheduled job. Each call performs a full sync. The fetcher can access everything the account can read, so give the account only the grants it needs. Use a separate OS identity for workloads you do not trust. See the [tested versions and limitations](docs/validation.md).

~~~text
Linux keyring / encrypted local store / mounted files / systemd / trusted JSON helper
                            ↓
                   vws → bw → Vaultwarden
                            ↓
                 verify scope, fetch, log out
                            ↓
              application stdin or VWS_* variable
~~~

This is a launcher for the [Password Manager CLI](https://bitwarden.com/help/cli/). It does not implement the Bitwarden Secrets Manager protocol or take a bws machine token. A personal API key authenticates a user. The user's own master password still unlocks the vault on each cold start. The credential provider handles that step for you.

## Provision one identity per service

Version 0.3.0 adds an operator-only Terraform workflow. Use the [backend and provisioning guide](docs/provisioning.md) to configure PostgreSQL or S3 remote state. Keep Terraform and its credentials off workload hosts.

~~~sh
# After provisioning the database and setting PG_CONN_STR
vws provision init --pg-schema vws_production
cp -n .vws-provision/terraform.tfvars.example .vws-provision/terraform.tfvars
# Edit the inputs and supply operator credentials as described in the guide.
vws provision plan
vws provision apply
vws provision status
~~~

Each service gets its own regular membership, collection and read-only grant. Invitations are the default. After acceptance and confirmation, use `vws provision profile` to export one credential-free configuration. Direct account registration is optional and requires a compatible server policy. Runtime commands still work without Terraform.

## Headless VPS

Use the same account configuration as on desktop. Replace its bootstrap table with the following. Choose a private, operator-controlled directory dedicated to the service.

~~~toml
[bootstrap]
type = "local"
directory = "/var/lib/vws/pilot"
~~~

Run `vws enroll` once from an interactive SSH terminal as the service user. Use `vws check` on later starts without a desktop or password prompt. The local provider keeps a machine-readable key beside the encrypted record. Anyone with both can decrypt it. Prefer mounted credentials on an existing Swarm or Kubernetes cluster. See [deployment choices](docs/deployment.md).

## Quick start on Linux

1. Create a dedicated user with its own password and personal API key. Invite it to **exactly one** organization as a regular user, grant **View items** on exactly one collection with passwords visible, accept, then confirm as owner. Keep its personal vault empty. Use a disposable login for testing.
2. Install a separately verified [bw release](https://github.com/bitwarden/clients/releases) and Rust with Cargo. This version uses GNU timeout at /usr/bin/timeout and a writable /dev/shm. Desktop enrollment also uses /usr/bin/secret-tool and a running Secret Service. Optional GUI prompts use Zenity.
3. Run the following as the user who will run the jobs. If a config already exists, edit it instead of installing the example. If `command -v vws` finds another CLI, use the [side-by-side install](#other-projects-and-command-names) below instead of the Cargo install line.

~~~sh
git clone https://github.com/sabino/vaultwarden-secrets.git
cd vaultwarden-secrets
cargo test --locked
cargo install --locked --path .
install -d -m 700 ~/.config/vws
test -e ~/.config/vws/config.toml || install -m 600 examples/config.toml ~/.config/vws/config.toml
~~~

4. Edit the [configuration](examples/config.toml). Specify your canonical HTTPS origin without a trailing slash, exact user email, personal client ID, organization UUID, collection UUID and absolute bw path. For the IDs, use the owner console organization and collection URLs or the ID fields of the signed-in CLI's organization and collection lists. Do not put the client secret or password here. Remove the sample items.demo section until you have an item.
5. Run the following. The first prompt takes only the personal client secret. The second takes the dedicated user's master password. Both are verified before replacing the configured record.

~~~sh
vws enroll --gui     # omit --gui for a masked terminal prompt
vws check            # independent login and fresh sync
vws list             # IDs and quoted names only, still potentially sensitive
~~~

6. Add an entry to the end of the same file. Replace the sample ID with the disposable login ID from the list. Each login must belong exclusively to the configured collection.

~~~toml
[items.pilot]
id = "10000000-0000-4000-8000-000000000004"
field = "password"
~~~

7. Verify delivery without printing the value. A successful check exits zero. The Python example reads until EOF. vws does not append a newline.

~~~sh
vws run pilot -- /usr/bin/python3 -c 'import sys; sys.exit(0 if sys.stdin.buffer.read() else 1)'
vws run pilot --env VWS_DEMO -- /bin/sh -c 'test -n "$VWS_DEMO"'
~~~

The child starts with a minimal PATH and, in environment mode, the requested VWS_* variable. Use an absolute executable, supply arguments after -- and keep secrets out of arguments. Login fields support password and username. Secure notes support notes. There is no plaintext get command. A trusted child can still expose its input. Child exit status is propagated on successful delivery.

## Operations

- Use `vws --config /absolute/private.toml check` for additional accounts. No configuration is read from the current directory by default. Use distinct service accounts for different trust boundaries.
- Re-run enroll after credential rotation. `vws forget` clears the keyring entry matching the configured server, client and collection. Run it before changing those IDs. With the local provider, forget removes the encrypted account and host key. It does not revoke any server credentials. Clearing this entry affects profiles using the same tuple.
- Use a fresh invocation after changing a shared item. No background refresh is performed for long-running applications. Expect a full login and sync per invocation. Use at job startup, not on each HTTP request.
- Read [deployment recipes](docs/deployment.md), [security boundaries](SECURITY.md) and [validation notes](docs/validation.md). This is an early release with no independent security audit.

## Project boundaries

Original launcher code is provided under MIT. The separate bw executable and external programs retain their own licenses. This repository includes no Bitwarden SDK or server code, no bundled bw binary, and no claim of official affiliation or formal clean-room certification. Review vendor licenses before distributing an image with additional tools.

## Other projects and command names

Several independent projects work with Vaultwarden secrets. [chennest/vws](https://github.com/chennest/vws) is a Go CLI for injecting environment variables. [Tacet](https://github.com/handsomecheung/tacet) uses a local agent. [rodaddy/vaultwarden-secrets](https://github.com/rodaddy/vaultwarden-secrets) provides a REST and MCP service. This repository focuses on a single collection, a fresh Password Manager session per job and headless credential providers.

For a side-by-side install, use a dedicated prefix and call the executable by absolute path. Use a separate configuration file as well. Do not overwrite another tool's binary or configuration.

~~~sh
cargo install --locked --path . --root "$HOME/.local/opt/vaultwarden-secrets"
install -d -m 700 "$HOME/.config/vaultwarden-secrets"
cfg="$HOME/.config/vaultwarden-secrets/config.toml"
test -e "$cfg" || install -m 600 examples/config.toml "$cfg"
# Edit the file as described in step 4 before enrolling.
"$HOME/.local/opt/vaultwarden-secrets/bin/vws" --config "$cfg" enroll
~~~
