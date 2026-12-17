mock_provider "vaultwarden" {}
variables {
  operator_email    = "ops@example.invalid"
  operator_password = uuid()
  endpoint          = "https://vault.example.invalid"
  organization_id   = "00000000-0000-4000-8000-000000000001"
  services = {
    billing = { email = "billing@example.invalid" }
    worker  = { email = "worker@example.invalid" }
  }
}
run "separate_grants" {
  command = apply
  assert {
    condition     = length(vaultwarden_organization_user.service) == 2 && length(vaultwarden_organization_collection.service) == 2 && length(vaultwarden_organization_collection_user.reader) == 2 && alltrue([for k, g in vaultwarden_organization_collection_user.reader : g.read_only && !g.manage && !g.hide_passwords && g.organization_user_id == vaultwarden_organization_user.service[k].id && g.collection_id == vaultwarden_organization_collection.service[k].id && !vaultwarden_organization_user.service[k].access_all && vaultwarden_organization_user.service[k].type == "User" && !vaultwarden_organization_user.service[k].auto_confirm])
    error_message = "Each regular member needs only its own matching read grant."
  }
}
run "reject_reused_email" {
  command = plan
  variables {
    services = {
      one = { email = "same@example.invalid" }
      two = { email = "SAME@example.invalid" }
    }
  }
  expect_failures = [var.services]
}
run "require_one_organization" {
  command = plan
  variables {
    create_organization = "Conflicting"
  }
  expect_failures = [var.organization_id]
}
run "registration_opt_in" {
  state_key = "registration"
  command   = plan
  variables {
    services = {
      one = { email = "one@example.invalid", register = true }
      two = { email = "two@example.invalid" }
    }
    registration_passwords = { one = "synthetic-only" }
  }
  assert {
    condition     = keys(vaultwarden_account_register.service) == ["one"]
    error_message = "Direct registration must only apply to opted-in users."
  }
}
