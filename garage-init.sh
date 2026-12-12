#!/bin/sh
set -eu
node=$(garage node id -q | cut -d@ -f1)
if ! garage layout show | grep -q 'Current cluster layout version: [1-9]'; then
  garage layout assign -z local -c 1G "$node"
  garage layout apply --version 1
fi
garage key info "$AWS_ACCESS_KEY_ID" || garage key import --yes -n artifacts "$AWS_ACCESS_KEY_ID" "$AWS_SECRET_ACCESS_KEY"
garage bucket info artifacts || garage bucket create artifacts
garage bucket allow artifacts --read --write --key "$AWS_ACCESS_KEY_ID"
