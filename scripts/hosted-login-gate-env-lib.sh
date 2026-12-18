#!/usr/bin/env bash

# QA login needs a registration issuer. Leave Identity v2 delivery and storage
# to explicit deployment settings. Never advertise placeholder SMTP credentials.
oasis7_hosted_login_gate_env_defaults() {
  case "${OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY:-}" in
    *[![:space:]]*) return 0 ;;
  esac
  printf 'OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY=%s\n' "$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')"
}
