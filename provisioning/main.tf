terraform {
  required_version = ">= 1.11.0, < 2.0.0"
  required_providers {
    vaultwarden = {
      source  = "ottramst/vaultwarden"
      version = "= 0.8.0"
    }
  }
}

provider "vaultwarden" {
  email           = var.operator_email
  master_password = var.operator_password
  endpoint        = var.endpoint
}

variable "endpoint" {
  type = string
  validation {
    condition     = can(regex("^https://[a-z0-9.-]+(:[0-9]+)?$", var.endpoint))
    error_message = "Use an HTTPS origin without a path."
  }
}
variable "organization_id" {
  type    = string
  default = null
  validation {
    condition     = (var.organization_id != null) != (var.create_organization != null)
    error_message = "Set exactly one of organization_id or create_organization."
  }
}
variable "create_organization" {
  type    = string
  default = null
}
variable "registration_passwords" {
  type      = map(string)
  default   = {}
  ephemeral = true
  sensitive = true
}

resource "vaultwarden_organization" "dedicated" {
  count = var.create_organization == null ? 0 : 1
  name  = var.create_organization
  lifecycle { prevent_destroy = true }
}
locals {
  org = var.organization_id != null ? var.organization_id : vaultwarden_organization.dedicated[0].id
}
variable "services" {
  type = map(object({
    email    = string
    register = optional(bool, false)
    confirm  = optional(bool, false)
    revoked  = optional(bool, false)
  }))
  validation {
    condition     = length(distinct([for s in values(var.services) : lower(trimspace(s.email))])) == length(var.services) && alltrue([for k, s in var.services : can(regex("^[a-z0-9][a-z0-9-]*$", k)) && can(regex("^[^@[:space:]]+@[^@[:space:]]+$", s.email))])
    error_message = "Use lowercase service slugs and a different email for each service."
  }
}

# Opt-in only. Requires a server admin token and an endpoint permitting direct registration.
resource "vaultwarden_account_register" "service" {
  for_each            = { for k, s in var.services : k => s if s.register }
  email               = each.value.email
  name                = each.key
  password_wo         = var.registration_passwords[each.key]
  password_wo_version = 1
  lifecycle { prevent_destroy = true }
}

resource "vaultwarden_organization_collection" "service" {
  for_each        = var.services
  organization_id = local.org
  name            = each.key
  lifecycle { prevent_destroy = true }
}
resource "vaultwarden_organization_user" "service" {
  for_each        = var.services
  organization_id = local.org
  email           = each.value.register ? vaultwarden_account_register.service[each.key].email : each.value.email
  type            = "User"
  access_all      = false
  auto_confirm    = each.value.confirm
  revoked         = each.value.revoked
  lifecycle { prevent_destroy = true }
}
resource "vaultwarden_organization_collection_user" "reader" {
  for_each             = var.services
  organization_id      = local.org
  collection_id        = vaultwarden_organization_collection.service[each.key].id
  organization_user_id = vaultwarden_organization_user.service[each.key].id
  read_only            = true
  hide_passwords       = false
  manage               = false
}
output "profiles" {
  value = { for k, s in var.services : k => {
    server       = var.endpoint
    email        = s.email
    organization = local.org
    collection   = vaultwarden_organization_collection.service[k].id
    client_id    = s.register ? "user.${vaultwarden_account_register.service[k].id}" : null
    status       = vaultwarden_organization_user.service[k].status
  } }
}
variable "operator_email" {
  type = string
}
variable "operator_password" {
  type      = string
  sensitive = true
  ephemeral = true
}
