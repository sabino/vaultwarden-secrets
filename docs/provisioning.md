# Provisioning service identities with Terraform

Vaultwarden Secrets 0.3.0 ships an operator command, `vws provision`. It runs the Terraform CLI with an embedded [module](../provisioning/main.tf) and a pinned [community provider](https://github.com/ottramst/terraform-provider-vaultwarden/tree/v0.8.0). No additional secrets server is needed. Operators need Terraform 1.11 or newer in the 1.x series on PATH (tested with 1.17.3). Runtime hosts need vws and bw only. The runtime Docker image does not contain Terraform.

| Component | Responsibility |
|---|---|
| Human owner | Retain recovery access, verify invitees and review grants |
| Provisioning operator | Manage the organization, users, collections and permissions |
| Remote backend | Store resource IDs, relationships and last applied status under a lock |
| Workload | Authenticate as one ordinary user and read its assigned collection |
| Workload credential provider | Supply only that user's API secret and master password |

Use one organization per administrative trust boundary. An organization admin can read its collections. A human can create the organization first and give a dedicated operator the Admin role. An operator creating a new organization is its owner. Use a separate OS account or isolated runner for provisioning. Never give workloads the state backend, operator password or server admin token.

## 1. Choose a backend before the first plan

Run the following commands from a private operator directory. The default working directory is .vws-provision. To change it, put `--dir /absolute/path` immediately after `provision` on every invocation. Use a dedicated directory and backend identity per environment. Never put passwords, cloud keys or database connection strings in Terraform files, shell arguments, logs, or plan artifacts.

### PostgreSQL (tested)

Use a durable PostgreSQL server on a private network with backups and a verified TLS certificate. Keep it separate from the Vaultwarden application database. Have a database administrator create an isolated database and role. For example, in psql as an administrator, use a unique random password at the masked prompt.

~~~sql
CREATE ROLE vws_operator LOGIN;
\password vws_operator
CREATE DATABASE vws_state OWNER vws_operator;
REVOKE ALL ON DATABASE vws_state FROM PUBLIC;
~~~

Restrict client IPs and require TLS in pg_hba.conf or the managed database firewall. On the trusted operator machine, provision the CA file and a mode-0600 PostgreSQL password file with a matching entry, or inject PG_CONN_STR from a protected runner secret. Use the actual hostname in the certificate.

~~~sh
umask 077
export PG_CONN_STR='postgres://vws_operator@db.example.org:5432/vws_state?sslmode=verify-full&sslrootcert=/etc/vws/db-ca.crt'
export PGPASSFILE="$HOME/.pgpass"
vws provision init --pg-schema vws_production
~~~

Use a unique lowercase schema. The [pg backend](https://developer.hashicorp.com/terraform/language/backend/pg) creates its state table and uses PostgreSQL advisory locks. The account needs schema creation privileges. Use a dedicated database since schemas alone do not isolate a privileged database role. Keep the connection environment available to every invocation. Validate server identity each time a runner is configured. Changing PG_CONN_STR can select a different database with the same schema name.

### Amazon S3 (configuration tested, no live AWS test)

Create a private bucket with public access blocked, mandatory TLS, versioning and encryption. Use an IAM role with short-lived credentials. Restrict s3:ListBucket to the required prefix and s3:GetObject / s3:PutObject to the exact state and lock objects. Allow s3:DeleteObject on the lock object only. The lock name is the key with .tflock appended. Include appropriate KMS permissions when using a customer-managed key. Review the [S3 backend policy](https://developer.hashicorp.com/terraform/language/backend/s3) for workspace and encryption requirements.

~~~sh
vws provision init --s3-bucket company-private-state --s3-key vws/prod/terraform.tfstate --region us-east-1
~~~

The generated backend enables encryption and native S3 lockfiles. Use the default workspace. Third-party object stores must support the required conditional writes. Test locking before using one.

### What stays on disk

Only the above backend types are generated. vws calls terraform init with a read-only provider lock, checks backend metadata before running other commands and never requests a saved plan. Terraform still caches plugins and backend **metadata** under .terraform. Its .terraform/terraform.tfstate is backend metadata. The managed resource state lives on the backend. [Terraform may write emergency local state](https://developer.hashicorp.com/terraform/language/state/backends) if a remote write fails. Protect that file, stop applies and follow Terraform recovery instructions before retrying. vws refuses top-level state files. Keep debug logging off and use a trusted Terraform installation, plugin configuration, environment and working directory. Do not inject extra Terraform files.

A vault note would need a custom backend for concurrency control, atomic updates, conflict recovery and independent access if the vault is offline. Keep state outside the system it provisions. A note can hold a non-secret recovery pointer such as the schema or bucket name.

## 2. Define identities

Copy the generated template once. Keep the edited inputs in a private configuration repository or secured runner storage, separate from the public source. The inputs are needed to reproduce a deployment. They are not credentials.

~~~sh
cp -n .vws-provision/terraform.tfvars.example .vws-provision/terraform.tfvars
~~~

Example terraform.tfvars for an existing organization:

~~~hcl
endpoint        = "https://vault.example.org"
operator_email  = "provisioner@example.org"
organization_id = "10000000-0000-4000-8000-000000000002"
services = {
  billing = { email = "svc-billing@example.org" }
  reports = { email = "svc-reports@example.org" }
}
~~~

For a new organization replace organization_id with `create_organization = "Automation"`. Keep that value on subsequent applies. Do not switch modes to refer to the created organization. Map keys are stable resource identities. The module gives each regular user one matching collection with visible passwords, read-only access and no management or all-collections grant. Other out-of-band grants are additive. Review existing memberships separately. Do not declare existing resources as new. Import them first following the provider documentation and review the next plan.

## 3. Plan and apply

For invitation mode unset VAULTWARDEN_ADMIN_TOKEN. Supply the operator's master password through a masked prompt or protected CI environment. Two-step login may require the operator's personal VAULTWARDEN_CLIENT_ID and VAULTWARDEN_CLIENT_SECRET as well. Do not use the workload user's credentials here.

~~~bash
set +x
unset VAULTWARDEN_ADMIN_TOKEN
read -rsp 'Operator master password: ' TF_VAR_operator_password
echo
export TF_VAR_operator_password
vws provision plan
vws provision apply
vws provision status
unset TF_VAR_operator_password
~~~

Plan and apply each produce a fresh plan. Apply asks for approval by default. Use --auto-approve only on a controlled runner after review. Both operations use a 60-second lock wait and one provider operation at a time. Status shows the last applied profiles, including emails and IDs. It does not contact Vaultwarden to refresh.

**Invitation flow (default).** Apply sends invitations on an SMTP-enabled server. Each recipient registers if needed and accepts. Check the hostname on the invitation, verify the user's identity and fingerprint, then set `confirm = true` for that service, review and apply again. The provider confirms accepted members. Set confirm back to false after confirmation for future invitations. Applications require Confirmed status. With SMTP disabled, existing users can be accepted automatically by Vaultwarden.

**Direct registration (explicit opt-in).** Set `register = true` for new accounts only on a server where the registration endpoint permits them. Provide VAULTWARDEN_ADMIN_TOKEN to the isolated operator in addition to the user credentials. Provide TF_VAR_registration_passwords as a protected JSON map from service names to independently generated master passwords. Retain the values in separate workload bootstrap stores. Supply the map again for plans and applies. Do not use shell literals or committed tfvars. The module passes ephemeral inputs to the provider's write-only password_wo argument. It never creates login items or reads personal API secrets into the provisioning state. The server admin token is highly privileged. Use invitation mode if possible.

Disabling SIGNUPS_VERIFY alone does not open registration. In [Vaultwarden 1.37.1](https://github.com/dani-garcia/vaultwarden/blob/1.37.1/src/api/identity.rs#L1067-L1093), a closed server with SMTP enabled still uses the invitation route. Do not open public signup to work around that. Direct registration was tested on a disposable loopback server with registration enabled and SMTP disabled. The provider can [replace and delete a registered account](https://github.com/ottramst/terraform-provider-vaultwarden/blob/v0.8.0/docs/resources/account_register.md) when changing its identity or password version. Never use replacement for rotation. The module uses prevent_destroy, which cannot protect a resource after its block is removed.

## 4. Wire a single workload

Get the user's personal client ID from the account security page. The membership ID differs from the account ID. For registered users the module already has the account ID, so omit --client-id. The CLI rejects an inconsistent ID. Export never overwrites an existing file.

~~~sh
vws provision profile billing --client-id user.10000000-0000-4000-8000-000000000001 \
  --mounted --bw /opt/bw/bw --out billing.toml
~~~

For Swarm or Kubernetes assign the matching profile as /run/secrets/config.toml. Mount just that user's client_secret and master_password alongside it. Use **different source secret names per workload** and the same in-container target names. Add item aliases as described in the [quick start](../README.md) before finalizing the profile. The single-account Swarm example is not a shared credential pool.

For a standalone VPS omit --mounted, choose the runtime bw path, and edit the generated local store directory to an absolute private path on that VPS if exporting on another host. Copy only the intended profile, verify the endpoint and install it mode 0600. Run these as the workload UID on the destination.

~~~sh
vws --config /etc/vws/billing.toml enroll
vws --config /etc/vws/billing.toml check
vws --config /etc/vws/billing.toml list
~~~

Enroll uses the service account's personal client secret and master password. They are not included in profile output. Give each workload a separate trusted UID or container. See [delivery options](deployment.md) and [security limits](../SECURITY.md).

## 5. Revoke and recover

Set `revoked = true` and `confirm = false` on a service, then plan and apply. Test a fresh workload run. Revocation removes organization access, but leaves the user and previously copied secrets intact. Rotate downstream credentials, remove bootstrap material and stop old consumers. Review plan before restoring access. Do not remove the map key as a substitute for revocation.

To recover a runner, restore the private inputs, backend credentials and same vws version. Initialize a clean directory with the identical backend arguments, copy terraform.tfvars, check status and plan. Stop if you see unexpected creations. Back up PostgreSQL or retain S3 object versions and rehearse restores. Quiesce all runners before migration. For an existing local state, use Terraform's native init -migrate-state with a protected backup and explicit operator review rather than starting an empty deployment. Verify lineage, serial, profile IDs and a no-change plan before retiring the old location.
