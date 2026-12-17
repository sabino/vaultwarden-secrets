#!/bin/sh
set -eu
mode=MODE_HERE
home=$(dirname "$0")
test "$HOME" = "$BITWARDENCLI_APPDATA_DIR"
test -z "${EXTRA-}"
org=@ORG@
col=@COL@
user=@USER@
item=@ITEM@
case "$1" in
 config) test -z "${BW_SESSION-}" && echo "$3" > server ;;
 status)
  server=$(cat server)
  state=unauthenticated
  if test -f logged; then state=locked; fi
  if test "$mode" = origin; then server=https://bad.invalid; fi
  if test "$mode" = identity; then user=wrong; fi
  echo "{\"serverUrl\":\"$server\",\"status\":\"$state\",\"userEmail\":\"demo@example.invalid\",\"userId\":\"$user\"}" ;;
 login) test "$BW_CLIENTSECRET" = private-test; test "$BW_CLIENTID" = user.$user; touch logged ;;
 unlock)
  test "$VWS_UNLOCK" = 'p@ss word '
  if test "$mode" = migrate && ! test -f retry; then touch retry; echo key_id_backfill 404 >&2; exit 1; fi
  if test "$mode" = wrongpass; then echo private-test >&2; exit 1; fi
  echo session-marker ;;
 sync) test "$BW_SESSION" = session-marker; test "$mode" != sync ;;
 logout) touch "$home/logout"; test "$mode" != logout ;;
 list|get)
  test "$BW_SESSION" = session-marker
  test -z "${VWS_UNLOCK-}${BW_CLIENTSECRET-}"
  case "$2" in
  organizations)
   more=''
   if test "$mode" = extra; then more=',{}'; fi
   echo "[{\"id\":\"$org\"}$more]" ;;
  collections)
   ro=true; hide=false; manage=false
   case "$mode" in
    wrongcol) col=other;; edit) ro=false;; hidden) hide=true;; manage) manage=true;;
   esac
   echo "[{\"id\":\"$col\",\"organizationId\":\"$org\",\"readOnly\":$ro,\"hidePasswords\":$hide,\"manage\":$manage}]" ;;
  item|items)
   value=field-marker; date=null; typ=1; ids="\"$col\""
   case "$mode" in
    personal) org=none;; different) item=other;; deleted) date=123;; multi) ids="$ids,\"extra\"";; empty) value='';; type) typ=2;; badjson) echo notes-marker; exit 0;;
   esac
   data="{\"name\":\"Demo\",\"id\":\"$item\",\"organizationId\":\"$org\",\"collectionIds\":[$ids],\"type\":$typ,\"deletedDate\":$date,\"login\":{\"password\":\"$value\"},\"notes\":\"notes-marker\"}"
   if test "$2" = items; then echo "[$data]"; else echo "$data"; fi ;;
  esac ;;
 *) exit 1 ;;
esac
