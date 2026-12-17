#!/bin/bash
# Run on an isolated Linux Docker host with disposable local storage.
set -euo pipefail
umask 077
repo=$(cd "$(dirname "$0")/../.." && pwd)
vws=$(realpath "${1:-$repo/target/debug/vws}")
bw=$(command -v bw)
[[ -x $vws && $bw = /* ]]
[[ -z ${DOCKER_HOST:-} && $(docker context show) = default ]] || { echo 'Use a local Docker daemon'; exit 1; }
lab=$(mktemp -d)
cleanup(){
  set +e
  for c in "${vw:-}" "${pg:-}"; do
    if [[ -n $c ]]; then docker rm -f "$c" >/dev/null; fi
  done
  rm -r -- "$lab"
}
trap cleanup EXIT
cd "$lab"
for name in ${!TF_@} ${!VAULTWARDEN_@} ${!PG@}; do unset "$name"; done
mkdir data cache
export TF_PLUGIN_CACHE_DIR="$lab/cache" TF_IN_AUTOMATION=1
for f in dbpw admin operator alpha bravo; do openssl rand -hex 32 > "$f"; done
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=127.0.0.1' -addext 'subjectAltName=IP:127.0.0.1' -keyout key.pem -out cert.pem 2>/dev/null
pg=$(docker run --rm -d --tmpfs /var/lib/postgresql/data:rw -p 127.0.0.1::5432 -e POSTGRES_PASSWORD_FILE=/pw -v "$lab/dbpw:/pw:ro" postgres:17-alpine)
vw=$(docker run --rm -d --user "$(id -u):$(id -g)" --cap-drop ALL \
  -e 'ROCKET_TLS={certs="/cert.pem",key="/key.pem"}' -e ROCKET_PORT=8080 \
  -e ADMIN_TOKEN_FILE=/admin-token -e SIGNUPS_ALLOWED=true -e SIGNUPS_VERIFY=false \
  -e LOGIN_RATELIMIT_MAX_BURST=200 -e ADMIN_RATELIMIT_MAX_BURST=200 \
  -e I_REALLY_WANT_VOLATILE_STORAGE=true -p 127.0.0.1::8080 \
  -v "$lab/data:/data" -v "$lab/admin:/admin-token:ro" -v "$lab/key.pem:/key.pem:ro" \
  -v "$lab/cert.pem:/cert.pem:ro" vaultwarden/server:1.37.1)
export TF_VAR_endpoint="https://$(docker port "$vw" 8080/tcp)"
export PG_CONN_STR="postgres://postgres:$(cat dbpw)@$(docker port "$pg" 5432/tcp)/postgres?sslmode=disable"
for i in {1..40};do
  if curl -fs --cacert cert.pem "$TF_VAR_endpoint/alive" >/dev/null && docker exec "$pg" pg_isready -h 127.0.0.1 -U postgres >/dev/null; then break; fi
  sleep 1
done
curl -fsS --cacert cert.pem "$TF_VAR_endpoint/alive" >/dev/null
export SSL_CERT_FILE="$lab/cert.pem"
printf '#!/bin/bash\nexport NODE_EXTRA_CA_CERTS=%q\nexec %q "$@"\n' "$lab/cert.pem" "$bw" > bw-test
chmod 700 bw-test
export TF_VAR_admin="$(cat admin)" TF_VAR_operator_password="$(cat operator)"
for d in seed fixtures; do
  mkdir "$d"
  cp "$repo/tests/e2e/$d/main.tf" "$d"
  cp "$repo/provisioning/provider.lock.hcl" "$d/.terraform.lock.hcl"
  terraform -chdir="$d" init -lockfile=readonly >/dev/null
done
terraform -chdir=seed apply -auto-approve >/dev/null
unset TF_VAR_admin
export VAULTWARDEN_ADMIN_TOKEN="$(cat admin)"
export TF_VAR_registration_passwords="$(python3 -c 'import json;print(json.dumps({k:open(k).read().strip() for k in ("alpha","bravo")}))')"
provision(){ "$vws" provision --dir "$@"; }
provision tf init --pg-schema pilot >/dev/null
cat > tf/terraform.tfvars <<VARS
endpoint="$TF_VAR_endpoint"
operator_email="operator@example.invalid"
create_organization="Automation"
services = {
 alpha = {email="alpha@example.invalid", register=true, confirm=true}
 bravo = {email="bravo@example.invalid", register=true, confirm=true}
}
VARS
provision tf plan >/dev/null
provision tf apply --auto-approve >/dev/null
echo 'Registered two accounts and provisioned organization, collections and grants.'
provision other init --pg-schema pilot >/dev/null
cp tf/terraform.tfvars other/
diff <(provision tf status) <(provision other status)
terraform -chdir=other plan -parallelism=1 -detailed-exitcode >/dev/null
echo 'Second client found the same state and zero drift.'
TF_VAR_profiles="$(provision tf status)" TF_VAR_passwords="$TF_VAR_registration_passwords" \
 VAULTWARDEN_ADMIN_TOKEN='' terraform -chdir=fixtures apply -auto-approve -parallelism=1 >/dev/null
python3 "$repo/tests/e2e/read.py" "$vws"
sed -i 's/alpha = {email/alpha = {revoked=true, email/' other/terraform.tfvars
provision other apply --auto-approve >/dev/null
if provision tf profile alpha --out denied.toml 2>err; then exit 1; fi
grep -q 'unconfirmed identity' err
if "$vws" --config alpha.toml check 2>err; then exit 1; fi
grep -q 'unexpected organization scope' err
"$vws" --config bravo.toml check
echo 'Revoked account denied. Other account retained access.'
