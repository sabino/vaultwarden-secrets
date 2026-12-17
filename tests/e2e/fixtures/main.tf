terraform {
  backend "pg" { schema_name = "fixtures" }
  required_version = ">= 1.11.0, < 2.0.0"
  required_providers {
    vaultwarden = {
      source  = "ottramst/vaultwarden"
      version = "= 0.8.0"
    }
  }
}
variable "operator_password" {
  type      = string
  sensitive = true
  ephemeral = true
}
variable "passwords" {
  type      = map(string)
  sensitive = true
  ephemeral = true
}
variable "profiles" {
  type = map(object({ email = string, organization = string, collection = string, server = string }))
}
provider "vaultwarden" {
  email           = "operator@example.invalid"
  master_password = var.operator_password
  endpoint        = var.profiles.alpha.server
}
resource "vaultwarden_item_login" "marker" {
  for_each        = var.profiles
  organization_id = each.value.organization
  collection_ids  = [each.value.collection]
  name            = each.key
  username        = "demo"
  password        = "test-only-${each.key}"
}
output "ids" {
  value = { for k, i in vaultwarden_item_login.marker : k => i.id }
}
provider "vaultwarden" {
  alias           = "alpha"
  email           = var.profiles.alpha.email
  master_password = var.passwords.alpha
  endpoint        = var.profiles.alpha.server
}
ephemeral "vaultwarden_user_api_key" "alpha" {
  provider = vaultwarden.alpha
}
resource "terraform_data" "alpha" {
  provisioner "local-exec" {
    command     = "umask 077; printf %s \"$KEY\" > alpha.key"
    environment = { KEY = ephemeral.vaultwarden_user_api_key.alpha.client_secret }
  }
}
provider "vaultwarden" {
  alias           = "bravo"
  email           = var.profiles.bravo.email
  master_password = var.passwords.bravo
  endpoint        = var.profiles.bravo.server
}
ephemeral "vaultwarden_user_api_key" "bravo" {
  provider = vaultwarden.bravo
}
resource "terraform_data" "bravo" {
  provisioner "local-exec" {
    command     = "umask 077; printf %s \"$KEY\" > bravo.key"
    environment = { KEY = ephemeral.vaultwarden_user_api_key.bravo.client_secret }
  }
}
