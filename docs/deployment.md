# Deployment recipes

Select exactly one bootstrap table. Every method returns the same two single-line UTF-8 values, client_secret and master_password. The client ID is a separate configuration value. All credentials here are for the automation user. No access to the Vaultwarden database is required.

## Desktop

~~~toml
[bootstrap]
type = "keyring"
~~~

Install libsecret tools and enable a [Secret Service](https://manpages.debian.org/testing/libsecret-tools/secret-tool.1.en.html) such as GNOME Keyring. Run vws enroll once on that desktop. Login keyring unlock can coincide with desktop login. Prefer systemd credentials or another machine identity for unattended hosts.

## Files, Docker and Kubernetes

~~~toml
[bootstrap]
type = "files"
directory = "/run/secrets"
~~~

Mount files named client_secret and master_password with mode 0400 or 0600, owned by the caller or root and readable by the caller. A final LF or CRLF is removed. Other spaces are preserved. Use a private config.toml with the same mode. File mode checks reject group-readable mounts. A mounted file supplied by a CSI driver, an agent or a memory filesystem works equally well. A regular plaintext file on disk is not recommended.

**Docker.** Build from the repository root. The image deliberately excludes the CLI and any account data. Use a separately verified Linux bw executable readable and executable by UID 10001. In the container config use `bw = "/opt/bw/bw"`. Prepare a restricted directory containing the three files above, readable by UID 10001. Keep that directory outside the build context.

~~~sh
docker build -t vws-local:0.1.0 .
docker run --rm --read-only --cap-drop ALL \
  -v /opt/vws/bw:/opt/bw/bw:ro \
  -v /run/vws-inputs:/run/secrets:ro \
  vws-local:0.1.0 check
~~~

The image runs a one-shot check by default. For a real job, provide a trusted application in the image and override the command with `run pilot -- /app/program`. A container cannot set the environment of an already running neighbor.

**Swarm and CapRover.** [Swarm secrets](https://docs.docker.com/engine/swarm/secrets/) are optional. Create the three versioned external secrets named in [swarm.yml](../examples/swarm.yml) from an existing secure source. Use protected stdin for secret creation, never literal shell arguments. Place bw on eligible nodes, label those nodes vws=ready and distribute the image privately. Pin by digest before use. Review with `docker stack config -c examples/swarm.yml`. Deploy as a separate stack with `docker stack deploy -c examples/swarm.yml vws-pilot`. Check the task with `docker stack ps vws-pilot`. A successful job exits. Rotate via new versioned secrets and redeploy. Remove the stack with `docker stack rm vws-pilot` before retiring unused secrets. Leave CapRover's main Vaultwarden service intact.

**Kubernetes.** The [Job](../examples/kubernetes.yaml) expects an existing vws-bootstrap [Secret](https://kubernetes.io/docs/concepts/configuration/secret/) containing config.toml, client_secret and master_password. Replace both image references with your private verified builds. The check image needs the separately approved bw executable. Only the init container sees the original projected volume. It stages owner-only copies in a memory-backed emptyDir for UID 10001. No Kubernetes API token is required. Apply narrow RBAC and encryption at rest or use an appropriate CSI source. Recreate the job after rotation. Verify with `kubectl apply --dry-run=server -f examples/kubernetes.yaml` before deploying to a chosen namespace.

## systemd

~~~toml
[bootstrap]
type = "systemd"
~~~

Use [systemd credentials](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#Credentials) named client_secret and master_password. vws reads CREDENTIALS_DIRECTORY provided by the unit. See [vws-check.service](../examples/vws-check.service). Install the two executables outside protected home directories. Protect /etc/vws/config.toml with mode 0600. Provision encrypted blobs with systemd-creds for the target host. Check TPM and host-key protection on that host. Use credential names matching the unit when encrypting. The example is a one-shot connectivity check, with no automatic startup.

## Cloud KMS and existing secret stores

~~~toml
[bootstrap]
type = "helper"
command = ["/opt/vws/aws-kms", "arn:aws:kms:REGION:ACCOUNT:key/KEY-ID", "/etc/vws/bootstrap.enc", "vws-pilot"]
~~~

The helper must exit zero and send just one JSON object to stdout. It runs directly with a 60-second timeout. No shell substitution occurs. A helper is trusted executable code. Authenticate it through a workload identity, managed identity or agent. Keep secret values out of TOML and arguments.

~~~json
{"client_secret":"EXAMPLE_ONLY","master_password":"EXAMPLE_ONLY"}
~~~

KMS decrypts an encrypted object. It does not retrieve a Vaultwarden field. Provision the small JSON object securely, encrypt it once and retain the ciphertext outside the repository. Restrict decrypt rights to the intended identity, key and context. Do not put secrets in encryption context metadata.

- [AWS KMS](https://docs.aws.amazon.com/cli/latest/reference/kms/decrypt.html) uses the [example helper](../examples/aws-kms) with AWS CLI, raw binary ciphertext and matching purpose context. Pin the executable search path in the service. AWS Secrets Manager can instead use a helper calling GetSecretValue and returning only SecretString.
- [Google Cloud KMS](https://cloud.google.com/sdk/gcloud/reference/kms/decrypt) can use a command array invoking the absolute gcloud path with kms decrypt, the selected key, location, keyring, --ciphertext-file=/etc/vws/bootstrap.enc and --plaintext-file=-.
- [Azure Key Vault](https://learn.microsoft.com/en-us/cli/azure/keyvault/secret?view=azure-cli-latest#az-keyvault-secret-show) can store the JSON object as a secret. Use the absolute az path with keyvault secret show, the vault and secret names, --query value and --output tsv.
- [HashiCorp Vault KV](https://developer.hashicorp.com/vault/docs/commands/kv/get) can keep the JSON object in a single field. Use the absolute vault path with kv get -field=bootstrap -mount=secret vws/pilot.

These are provider contracts and examples. They do not provision cloud identities, enforce provider policies or include cloud SDKs. Test each integration under the target workload identity. For any less-trusted consumer, isolate the bootstrap provider as described in [the security model](../SECURITY.md).
